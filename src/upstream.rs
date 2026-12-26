//! Where new versions are published: GitHub releases, JSON manifests, RPM repositories, and OCI registries.

use crate::util::{fetch, fetch_cached, fetch_json, final_url_until, fnv1a, http_client, http_client_no_redirect, http_runtime, pipe, rpm_compare, strip_v, write_cache_atomic};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub struct Asset {
    pub name: String,
    pub url: String,
    /// Lowercase hex SHA-256 when GitHub lists one.
    pub sha256: Option<String>,
}

pub struct Release {
    pub version: String,
    pub page: String,
    pub assets: Vec<Asset>,
}

/// Latest non-draft, non-prerelease GitHub release of "owner/repo", with its files.
/// Uses the API; if it refuses (hourly limit, bad token), reads the public release page instead.
/// Versions keep their tag's text apart from a leading `v`, so `exact = true` sees every change.
pub fn github(repo: &str) -> Result<Release, String> {
    match github_api(repo) {
        Err(e) if e.starts_with("GitHub's API") => github_page(repo).map_err(|p| format!("{e} ({p})")),
        r => r,
    }
}

fn github_redirect_done(url: &str) -> bool {
    raw_tag(url).is_some() || url.trim_end_matches('/').ends_with("/releases")
}

fn github_page(repo: &str) -> Result<Release, String> {
    let page = final_url_until(&format!("https://github.com/{repo}/releases/latest"), github_redirect_done)?;
    let raw_tag = raw_tag(&page).ok_or_else(|| format!("{repo} has no published release on GitHub"))?;
    // The page we land on names the repo as GitHub spells it now (after renames).
    let base = page.split("/releases/tag/").next().unwrap_or_default().to_string();
    let html = fetch(&format!("{base}/releases/expanded_assets/{raw_tag}"))?;
    let assets = page_assets(&String::from_utf8_lossy(&html), raw_tag);
    Ok(Release { version: strip_v(&decode(raw_tag)), page, assets })
}

/// Download links (and SHA-256 digests, when listed) on a release's "expanded_assets" page.
fn page_assets(html: &str, raw_tag: &str) -> Vec<Asset> {
    let marker = format!("/releases/download/{raw_tag}/");
    let mut out: Vec<Asset> = vec![];
    for (i, _) in html.match_indices("href=\"/") {
        let href = &html[i + 6..];
        let Some(path) = href.split('"').next() else { continue };
        let Some((_, file)) = path.split_once(&marker) else { continue };
        if file.is_empty() || file.contains('/') {
            continue;
        }
        let name = decode(file);
        if out.iter().any(|a| a.name == name) {
            continue;
        }
        // GitHub shows "Copy to clipboard digest for <name>" with value="sha256:<hex>".
        let sha256 = html
            .split_once(&format!("digest for {name}\""))
            // Only inside that file's own element.
            .and_then(|(_, rest)| rest.split('>').next())
            .and_then(|element| element.split_once("value=\"sha256:"))
            .and_then(|(_, rest)| rest.split('"').next())
            .filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
            .map(str::to_lowercase);
        out.push(Asset { name, url: format!("https://github.com{path}"), sha256 });
    }
    out
}

fn github_api(repo: &str) -> Result<Release, String> {
    release_json(&fetch_json(&format!("https://api.github.com/repos/{repo}/releases/latest"))?)
}

/// Latest release of "host/owner/repo" on a Gitea or Forgejo site, whose API answers like GitHub's.
pub fn gitea(repo: &str) -> Result<Release, String> {
    let (host, path) = repo.split_once('/').ok_or("gitea should be host/owner/repo")?;
    release_json(&fetch_json(&format!("https://{host}/api/v1/repos/{path}/releases/latest"))?)
}

/// A page that holds nothing but a version.
pub fn text(url: &str) -> Result<String, String> {
    let body = fetch(url)?;
    let v = String::from_utf8_lossy(&body).trim().to_string();
    if v.is_empty() || v.len() > 60 || v.contains(char::is_whitespace) || !crate::util::has_number(&v) {
        return Err(format!("{url} isn't a plain version"));
    }
    Ok(v)
}

/// Newest version of a package in an apt repository's "Packages" file, with its .deb.
pub fn apt(url: &str, name: &str) -> Result<Release, String> {
    let base = url.split_once("/dists/").ok_or("apt_repo should be the address of a Packages file, with /dists/ in it")?.0;
    let body = fetch_cached(url)?;
    newest_deb(&String::from_utf8_lossy(&body), base, name).ok_or_else(|| format!("{name} not found in {url}"))
}

fn newest_deb(packages: &str, base: &str, name: &str) -> Option<Release> {
    packages
        .split("\n\n")
        .filter_map(|block| {
            let field = |key: &str| block.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':')).map(str::trim);
            (field("Package") == Some(name)).then_some(())?;
            let (version, file) = (field("Version")?, field("Filename")?);
            let asset = Asset {
                name: file.rsplit('/').next()?.to_string(),
                url: format!("{base}/{file}"),
                sha256: field("SHA256").map(str::to_lowercase),
            };
            Some(Release { version: version.to_string(), page: String::new(), assets: vec![asset] })
        })
        .max_by(|a, b| rpm_compare(&a.version, &b.version))
}

/// Newest stable version of a package in Google's Android SDK list.
pub fn android_sdk(package: &str) -> Result<String, String> {
    let xml = fetch_cached("https://dl.google.com/android/repository/repository2-3.xml")?;
    stable_sdk(&String::from_utf8_lossy(&xml), package).ok_or_else(|| format!("{package} not found in the Android SDK list"))
}

fn stable_sdk(xml: &str, package: &str) -> Option<String> {
    let open = format!("<remotePackage path=\"{package}\">");
    xml.split(open.as_str())
        .skip(1)
        .filter_map(|rest| rest.split("</remotePackage>").next())
        // channel-0 is stable; the others are beta, dev and canary.
        .filter(|p| p.contains("ref=\"channel-0\""))
        .filter_map(|p| {
            let part = |tag: &str| p.split_once(&format!("<{tag}>")).and_then(|(_, r)| r.split('<').next()).map(str::trim);
            Some(format!("{}.{}.{}", part("major")?, part("minor").unwrap_or("0"), part("micro").unwrap_or("0")))
        })
        .max_by(|a, b| rpm_compare(a, b))
}

/// A release as GitHub's API (and Gitea's) describes it.
fn release_json(v: &serde_json::Value) -> Result<Release, String> {
    let tag = v["tag_name"].as_str().filter(|t| !t.trim().is_empty()).ok_or("the release has no tag")?;
    let assets = v["assets"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    Some(Asset {
                        name: x["name"].as_str()?.to_string(),
                        url: x["browser_download_url"].as_str()?.to_string(),
                        sha256: x["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_lowercase),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Release { version: strip_v(tag), page: v["html_url"].as_str().unwrap_or_default().to_string(), assets })
}

/// Latest release version and page of "owner/repo", for checks.
/// Reads the `Location` header from `releases/latest` in 1 round-trip (stopping as soon as the
/// tag URL is seen, while still following repo renames), and only asks the API if that gives no answer.
pub fn github_latest(repo: &str) -> Result<(String, String), String> {
    let none = || format!("{repo} has no published release on GitHub");
    match final_url_until(&format!("https://github.com/{repo}/releases/latest"), github_redirect_done) {
        Ok(page) => match raw_tag(&page) {
            Some(tag) => Ok((strip_v(&decode(tag)), page.clone())),
            // GitHub sends repos without a release to their /releases list.
            None if page.trim_end_matches('/').ends_with("/releases") => Err(none()),
            None => github_api(repo).map(|r| (r.version, r.page)),
        },
        // The page didn't load (network, private repo): the API may still answer.
        Err(_) => github_api(repo).map(|r| (r.version, r.page)).map_err(|e| if e.contains("404") { none() } else { e }),
    }
}

/// The tag in "https://github.com/o/r/releases/tag/<tag>", still URL-encoded.
fn raw_tag(url: &str) -> Option<&str> {
    let t = url.split_once("/releases/tag/")?.1.split(['?', '#']).next()?;
    (!t.is_empty()).then_some(t)
}

/// Undo URL encoding ("v1.2%2B3" -> "v1.2+3").
fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// A version string or number at a JSON pointer such as "/distros/linux-x86_64/version".
pub fn json(url: &str, pointer: &str) -> Result<String, String> {
    version_at(&fetch_json(url)?, url, pointer)
}

/// The version at `pointer` in a JSON document fetched from `url`.
fn version_at(v: &serde_json::Value, url: &str, pointer: &str) -> Result<String, String> {
    match v.pointer(pointer) {
        Some(serde_json::Value::String(s)) if !s.trim().is_empty() => Ok(s.trim().to_string()),
        Some(serde_json::Value::Number(n)) => Ok(n.to_string()),
        // A version as a list of parts, e.g. "host_version": [2, 0, 101081].
        Some(serde_json::Value::Array(parts)) if !parts.is_empty() && parts.iter().all(|p| p.is_u64()) => {
            Ok(parts.iter().map(|p| p.to_string()).collect::<Vec<_>>().join("."))
        }
        Some(other) => Err(format!("{pointer} in {url} is {other}, not a version")),
        None => Err(format!("{pointer} not found in {url}")),
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct RpmCacheEntry {
    href: String,
    version: String,
}

/// Newest "[epoch:]version-release" of `name` for this machine's CPU in an RPM repository
/// (reads repodata/primary.xml, caching the resolved version by primary href so unchanged
/// repos skip downloading and decompressing primary.xml completely).
pub fn rpm_repo(base: &str, name: &str) -> Result<String, String> {
    let arch = std::env::consts::ARCH;
    let base = base.replace("$basearch", arch).trim_end_matches('/').to_string();
    let repomd = String::from_utf8_lossy(&fetch_cached(&format!("{base}/repodata/repomd.xml"))?).into_owned();
    let href = primary_href(&repomd).ok_or("repomd.xml lists no primary data")?;

    let cache_key = format!("{base}\0{name}\0{arch}");
    let cache_path = crate::config::cache_dir().join("rpm").join(format!("{:016x}.json", fnv1a(cache_key.as_bytes())));
    if let Ok(bytes) = std::fs::read(&cache_path) {
        if let Ok(entry) = serde_json::from_slice::<RpmCacheEntry>(&bytes) {
            if entry.href == href {
                return Ok(entry.version);
            }
        }
    }

    let raw = fetch(&format!("{base}/{href}"))?;
    let xml = match href.rsplit('.').next() {
        Some("gz") => pipe("gzip", raw)?,
        Some("zst") => pipe("zstd", raw)?,
        Some("xz") => pipe("xz", raw)?,
        Some("bz2") => pipe("bzip2", raw)?,
        _ => raw,
    };
    let version = newest_in_primary(&String::from_utf8_lossy(&xml), name, arch)
        .ok_or_else(|| format!("{name} for {arch} not found in {base}"))?;
    if let Ok(json) = serde_json::to_vec(&RpmCacheEntry { href, version: version.clone() }) {
        let _ = write_cache_atomic(&cache_path, &json);
    }
    Ok(version)
}

// ── Fast direct OCI registry inspection ───────────────────────────────────────

pub struct OciInfo {
    pub digest: String,
    pub version: Option<String>,
}

const OCI_ACCEPT: &str = "application/vnd.oci.image.manifest.v1+json, application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.v2+json, application/vnd.docker.distribution.manifest.list.v2+json";

fn goarch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "arm" => "arm",
        "riscv64" => "riscv64",
        other => other,
    }
}

/// Split "ghcr.io/ublue-os/bazzite:stable" into (registry, repository, reference).
pub(crate) fn parse_oci_ref(image: &str) -> Option<(String, String, String)> {
    let image = image.trim();
    if image.is_empty() {
        return None;
    }
    let (registry, rest) = match image.split_once('/') {
        // Podman writes Docker Hub's name, but its registry has another address.
        Some(("docker.io" | "index.docker.io", rest)) => {
            ("registry-1.docker.io".to_string(), if rest.contains('/') { rest.to_string() } else { format!("library/{rest}") })
        }
        Some((first, rest)) if first.contains('.') || first.contains(':') || first == "localhost" => {
            (first.to_string(), rest.to_string())
        }
        Some(_) => ("registry-1.docker.io".to_string(), image.to_string()),
        None => ("registry-1.docker.io".to_string(), format!("library/{image}")),
    };
    let (repo, reference) = if let Some((r, d)) = rest.split_once('@') {
        (r.to_string(), d.to_string())
    } else if let Some((r, t)) = rest.rsplit_once(':') {
        if !t.contains('/') { (r.to_string(), t.to_string()) } else { (rest, "latest".to_string()) }
    } else {
        (rest, "latest".to_string())
    };
    if repo.is_empty() || reference.is_empty() {
        return None;
    }
    Some((registry, repo, reference))
}

/// Parse `Bearer realm="...",service="...",scope="..."` from WWW-Authenticate.
fn parse_bearer_challenge(header: &str) -> Option<(String, Option<String>, Option<String>)> {
    let rest = header.trim().strip_prefix("Bearer ").or_else(|| header.trim().strip_prefix("bearer "))?;
    let mut realm = None;
    let mut service = None;
    let mut scope = None;
    for part in rest.split(',') {
        let Some((k, v)) = part.trim().split_once('=') else { continue };
        let val = v.trim().trim_matches('"').to_string();
        match k.trim().to_ascii_lowercase().as_str() {
            "realm" => realm = Some(val),
            "service" => service = Some(val),
            "scope" => scope = Some(val),
            _ => {}
        }
    }
    Some((realm?, service, scope))
}

fn oci_token_cache() -> &'static Mutex<HashMap<(String, String), (String, Instant)>> {
    static TOKENS: OnceLock<Mutex<HashMap<(String, String), (String, Instant)>>> = OnceLock::new();
    TOKENS.get_or_init(Default::default)
}

async fn fetch_bearer_token(url: &str) -> Result<(String, Duration), String> {
    let resp = http_client().get(url).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("token endpoint returned {}", resp.status()));
    }
    let v: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
    let tok = v["token"]
        .as_str()
        .or_else(|| v["access_token"].as_str())
        .filter(|t| !t.is_empty())
        .ok_or("no token in registry response")?
        .to_string();
    let ttl = v["expires_in"].as_u64().unwrap_or(180).clamp(30, 600);
    Ok((tok, Duration::from_secs(ttl.saturating_sub(15))))
}

/// Query an OCI/Docker registry directly over HTTP/2.
/// If the remote digest matches one of `skip_version_for` (e.g., the already-booted or staged image),
/// returns immediately after a single HEAD request without downloading the manifest or config blob!
pub fn oci_inspect(image: &str, skip_version_for: &[&str]) -> Result<OciInfo, String> {
    let (registry, repo, reference) = parse_oci_ref(image).ok_or("invalid image reference")?;
    let skip: Vec<String> = skip_version_for.iter().map(|s| (*s).to_string()).collect();

    http_runtime().block_on(async move {
        let key = (registry.clone(), repo.clone());
        let mut token = oci_token_cache()
            .lock()
            .ok()
            .and_then(|m| m.get(&key).filter(|(_, exp)| Instant::now() < *exp).map(|(t, _)| t.clone()));

        // Fast path for ghcr.io and Docker Hub: fetch anonymous pull token directly, saving a 401 RTT.
        if token.is_none() {
            let direct = match registry.as_str() {
                "ghcr.io" => Some(format!("https://ghcr.io/token?scope=repository:{repo}:pull")),
                "registry-1.docker.io" => Some(format!("https://auth.docker.io/token?service=registry.docker.io&scope=repository:{repo}:pull")),
                _ => None,
            };
            if let Some(tok_url) = direct {
                if let Ok((tok, ttl)) = fetch_bearer_token(&tok_url).await {
                    if let Ok(mut m) = oci_token_cache().lock() {
                        m.insert(key.clone(), (tok.clone(), Instant::now() + ttl));
                    }
                    token = Some(tok);
                }
            }
        }

        let manifest_url = format!("https://{registry}/v2/{repo}/manifests/{reference}");
        let send_manifest = |method: reqwest::Method, url: &str, tok: Option<&str>| {
            let mut req = http_client_no_redirect().request(method, url).header(reqwest::header::ACCEPT, OCI_ACCEPT);
            if let Some(t) = tok {
                req = req.bearer_auth(t);
            }
            req.send()
        };

        let mut resp = send_manifest(reqwest::Method::HEAD, &manifest_url, token.as_deref())
            .await
            .map_err(|e| e.to_string())?;

        // Handle 401 Bearer challenge (also retries if cached token expired).
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            let www = resp
                .headers()
                .get(reqwest::header::WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok())
                .ok_or("registry requires auth")?
                .to_string();
            let (realm, service, scope) = parse_bearer_challenge(&www).ok_or("unsupported registry auth")?;
            let mut tok_url = reqwest::Url::parse(&realm).map_err(|e| e.to_string())?;
            if tok_url.scheme() != "https" {
                return Err("non-https auth realm".into());
            }
            {
                let mut q = tok_url.query_pairs_mut();
                if let Some(s) = service {
                    q.append_pair("service", &s);
                }
                if let Some(s) = scope {
                    q.append_pair("scope", &s);
                }
            }
            let (tok, ttl) = fetch_bearer_token(tok_url.as_str()).await?;
            if let Ok(mut m) = oci_token_cache().lock() {
                m.insert(key.clone(), (tok.clone(), Instant::now() + ttl));
            }
            token = Some(tok);
            resp = send_manifest(reqwest::Method::HEAD, &manifest_url, token.as_deref())
                .await
                .map_err(|e| e.to_string())?;
        }

        if !resp.status().is_success() {
            return Err(format!("registry returned {}", resp.status()));
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let mut digest = resp
            .headers()
            .get("docker-content-digest")
            .and_then(|v| v.to_str().ok())
            .filter(|d| !d.is_empty())
            .map(str::to_string)
            .ok_or("registry returned no digest")?;

        let is_index = content_type.contains("index.v1+json") || content_type.contains("manifest.list.v2+json");

        // Fast path: single-arch manifest matching booted or staged digest!
        if !is_index && skip.iter().any(|s| s == &digest) {
            return Ok(OciInfo { digest, version: None });
        }

        // Fetch manifest (or index) body.
        let mut manifest_resp = send_manifest(reqwest::Method::GET, &manifest_url, token.as_deref())
            .await
            .map_err(|e| e.to_string())?;
        if !manifest_resp.status().is_success() {
            return Err(format!("manifest GET returned {}", manifest_resp.status()));
        }
        let mut manifest: serde_json::Value = manifest_resp.json().await.map_err(|e| e.to_string())?;

        if is_index {
            let want_arch = goarch();
            let chosen = manifest["manifests"]
                .as_array()
                .and_then(|arr| {
                    arr.iter().find(|m| {
                        m["platform"]["os"].as_str() == Some("linux")
                            && m["platform"]["architecture"].as_str() == Some(want_arch)
                    })
                })
                .and_then(|m| m["digest"].as_str())
                .ok_or("no matching platform manifest in index")?
                .to_string();
            digest = chosen;
            if skip.iter().any(|s| s == &digest) {
                return Ok(OciInfo { digest, version: None });
            }
            let sub_url = format!("https://{registry}/v2/{repo}/manifests/{digest}");
            manifest_resp = send_manifest(reqwest::Method::GET, &sub_url, token.as_deref())
                .await
                .map_err(|e| e.to_string())?;
            if !manifest_resp.status().is_success() {
                return Err(format!("platform manifest GET returned {}", manifest_resp.status()));
            }
            manifest = manifest_resp.json().await.map_err(|e| e.to_string())?;
        }

        // Check manifest annotations first (avoids even the config blob request when present).
        if let Some(ver) = manifest["annotations"]["org.opencontainers.image.version"].as_str().filter(|v| !v.is_empty()) {
            return Ok(OciInfo { digest, version: Some(ver.to_string()) });
        }

        // Fetch image config blob to read Labels["org.opencontainers.image.version"].
        let version = if let Some(cfg_digest) = manifest["config"]["digest"].as_str().filter(|d| !d.is_empty()) {
            let blob_url = format!("https://{registry}/v2/{repo}/blobs/{cfg_digest}");
            let mut req = http_client().get(&blob_url);
            if let Some(t) = token.as_deref() {
                req = req.bearer_auth(t);
            }
            match req.send().await {
                Ok(r) if r.status().is_success() => r
                    .json::<serde_json::Value>()
                    .await
                    .ok()
                    .and_then(|v| v["config"]["Labels"]["org.opencontainers.image.version"].as_str().map(str::to_string)),
                _ => None,
            }
        } else {
            None
        };

        Ok(OciInfo { digest, version })
    })
}

fn primary_href(repomd: &str) -> Option<String> {
    let start = repomd.find("<data type=\"primary\">")?;
    let block = &repomd[start..];
    let block = &block[..block.find("</data>")?];
    attr(block, "location", "href")
}

fn newest_in_primary(xml: &str, name: &str, arch: &str) -> Option<String> {
    let wanted = format!("<name>{name}</name>");
    let arches = [format!("<arch>{arch}</arch>"), "<arch>noarch</arch>".to_string()];
    xml.split("<package ")
        .skip(1)
        .filter(|p| p.contains(&wanted) && arches.iter().any(|a| p.contains(a.as_str())))
        .filter_map(|p| {
            let ver = attr(p, "version", "ver")?;
            let rel = attr(p, "version", "rel").filter(|r| !r.is_empty());
            let epoch = attr(p, "version", "epoch").filter(|e| e != "0" && !e.is_empty());
            Some(evr(epoch.as_deref(), &ver, rel.as_deref()))
        })
        .max_by(|a, b| rpm_compare(a, b))
}

/// "epoch:version-release", leaving out a zero epoch and a missing release.
pub fn evr(epoch: Option<&str>, ver: &str, rel: Option<&str>) -> String {
    let mut s = String::new();
    if let Some(e) = epoch.filter(|e| !e.is_empty() && *e != "0") {
        s.push_str(e);
        s.push(':');
    }
    s.push_str(ver);
    if let Some(r) = rel.filter(|r| !r.is_empty()) {
        s.push('-');
        s.push_str(r);
    }
    s
}

/// Value of `key="..."` on the first `<tag ...>` in `xml`.
fn attr(xml: &str, tag: &str, key: &str) -> Option<String> {
    let start = xml.find(&format!("<{tag} "))?;
    let element = &xml[start..start + xml[start..].find('>')?];
    let needle = format!(" {key}=\"");
    let from = element.find(&needle)? + needle.len();
    Some(element[from..from + element[from..].find('"')?].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_apt_and_android_lists() {
        let p = "Package: app\nVersion: 1.9.0\nFilename: pool/app_1.9.0.deb\nSHA256: AA\n\nPackage: app\nVersion: 1.10.0\nFilename: pool/app_1.10.0.deb\nSHA256: BB\n\nPackage: other\nVersion: 9\nFilename: pool/o.deb\n";
        let r = newest_deb(p, "https://x.y/apt", "app").unwrap();
        assert_eq!((r.version.as_str(), r.assets[0].url.as_str()), ("1.10.0", "https://x.y/apt/pool/app_1.10.0.deb"));
        assert_eq!(r.assets[0].sha256.as_deref(), Some("bb"));
        assert!(newest_deb(p, "", "missing").is_none());

        let sdk = |c: u8, m: u8| format!("<remotePackage path=\"platform-tools\"><major>37</major>\n<minor>0</minor><micro>{m}</micro><channelRef ref=\"channel-{c}\"/></remotePackage>");
        assert_eq!(stable_sdk(&(sdk(2, 4) + &sdk(0, 3)), "platform-tools").as_deref(), Some("37.0.3"));
        assert_eq!(stable_sdk(&sdk(2, 4), "platform-tools"), None);
    }


    #[test]
    fn reads_attributes() {
        let xml = r#"<package type="rpm"><name>example</name><version epoch="0" ver="v0.2026" rel="1"/></package>"#;
        assert_eq!(attr(xml, "version", "ver").as_deref(), Some("v0.2026"));
        // `ver="` must not match inside `server="`.
        let xml = r#"<version server="x" ver="1.0" rel="1"/>"#;
        assert_eq!(attr(xml, "version", "ver").as_deref(), Some("1.0"));
    }

    #[test]
    fn picks_newest_for_this_arch() {
        let xml = r#"<metadata>
<package type="rpm"><name>example-terminal</name><arch>aarch64</arch><version epoch="0" ver="0.2026.12.09" rel="1"/></package>
<package type="rpm"><name>example-terminal</name><arch>x86_64</arch><version epoch="0" ver="0.2026.12.02" rel="1"/></package>
<package type="rpm"><name>example-terminal</name><arch>x86_64</arch><version epoch="0" ver="0.2026.12.02" rel="2"/></package>
<package type="rpm"><name>example-terminal-preview</name><arch>x86_64</arch><version epoch="0" ver="9.9" rel="1"/></package>
</metadata>"#;
        assert_eq!(newest_in_primary(xml, "example-terminal", "x86_64").as_deref(), Some("0.2026.12.02-2"));
        assert_eq!(newest_in_primary(xml, "example-terminal", "aarch64").as_deref(), Some("0.2026.12.09-1"));
        assert_eq!(newest_in_primary(xml, "example-editor", "x86_64"), None);
    }

    #[test]
    fn finds_primary_location() {
        let repomd = r#"<repomd><data type="filelists"><location href="repodata/f.xml.gz"/></data>
<data type="primary"><checksum>x</checksum><location href="repodata/abc-primary.xml.zst"/></data></repomd>"#;
        assert_eq!(primary_href(repomd).as_deref(), Some("repodata/abc-primary.xml.zst"));
    }

    #[test]
    fn evr_strings() {
        assert_eq!(evr(Some("0"), "1.2", Some("3.fc45")), "1.2-3.fc45");
        assert_eq!(evr(Some("2"), "1.2", None), "2:1.2");
    }

    #[test]
    fn reads_assets_from_release_page() {
        let html = r#"<a href="/o/r/releases/download/v1.1.3/r-v1.1.3.tar.gz" rel="nofollow">
<a href="/O/R/releases/download/v1.1.3/App-x86_64.AppImage">x</a>
<span>sha256:aaaa</span><clipboard-copy aria-label="Copy to clipboard digest for App-x86_64.AppImage" type="button" value="sha256:7D389D5EC95EFCD280A59BB7BB93B2EDF568CE08345F78C7862901F42DDB307B">
<a href="/o/r/releases/download/v1.1.3/App-x86_64.AppImage">"#;
        let assets = page_assets(html, "v1.1.3");
        let names: Vec<&str> = assets.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["r-v1.1.3.tar.gz", "App-x86_64.AppImage"]);
        assert_eq!(assets[1].url, "https://github.com/O/R/releases/download/v1.1.3/App-x86_64.AppImage");
        assert_eq!(assets[1].sha256.as_deref(), Some("7d389d5ec95efcd280a59bb7bb93b2edf568ce08345f78c7862901f42ddb307b"));
        assert!(assets[0].sha256.is_none());
        // A digest further down the page belongs to another file.
        let html = r#"<a href="/o/r/releases/download/v1/A.AppImage"><clipboard-copy aria-label="Copy to clipboard digest for A.AppImage" value="sha512:x">
<clipboard-copy aria-label="Copy to clipboard digest for B" value="sha256:7d389d5ec95efcd280a59bb7bb93b2edf568ce08345f78c7862901f42ddb307b">"#;
        assert!(page_assets(html, "v1")[0].sha256.is_none());
    }

    #[test]
    fn reads_tags_from_redirects() {
        assert_eq!(raw_tag("https://github.com/example/app/releases/tag/v0.18.0"), Some("v0.18.0"));
        assert_eq!(raw_tag("https://github.com/o/r/releases/tag/v1.2%2Bb3?x=1"), Some("v1.2%2Bb3"));
        assert_eq!(decode("v1.2%2Bb3"), "v1.2+b3");
        assert_eq!(raw_tag("https://github.com/o/r/releases"), None);
        assert_eq!(raw_tag(""), None);
    }

    #[test]
    fn json_versions_can_be_lists() {
        let doc = serde_json::json!({"full": {"host_version": [2, 0, 101081]}, "bad": [], "mixed": [1, "x"]});
        assert_eq!(version_at(&doc, "u", "/full/host_version").unwrap(), "2.0.101081");
        assert!(version_at(&doc, "u", "/bad").is_err());
        assert!(version_at(&doc, "u", "/mixed").is_err());
    }

    #[test]
    fn json_numbers_keep_their_digits() {
        let v: serde_json::Value = serde_json::from_str(r#"{"version": 1.10}"#).unwrap();
        match v.pointer("/version") {
            Some(serde_json::Value::Number(n)) => assert_eq!(n.to_string(), "1.10"),
            _ => panic!("not a number"),
        }
    }

    #[test]
    fn newest_uses_rpm_order() {
        let xml = r#"<package type="rpm"><name>a</name><arch>noarch</arch><version epoch="0" ver="1.2" rel="10"/></package>
<package type="rpm"><name>a</name><arch>noarch</arch><version epoch="0" ver="1.2.1" rel="1"/></package>"#;
        assert_eq!(newest_in_primary(xml, "a", "x86_64").as_deref(), Some("1.2.1-1"));
    }

    #[test]
    fn parses_oci_refs_and_bearer_challenges() {
        assert_eq!(
            parse_oci_ref("ghcr.io/ublue-os/bazzite-nvidia-open:stable"),
            Some(("ghcr.io".into(), "ublue-os/bazzite-nvidia-open".into(), "stable".into()))
        );
        assert_eq!(
            parse_oci_ref("quay.io/fedora/fedora-silverblue:42"),
            Some(("quay.io".into(), "fedora/fedora-silverblue".into(), "42".into()))
        );
        assert_eq!(
            parse_oci_ref("ubuntu"),
            Some(("registry-1.docker.io".into(), "library/ubuntu".into(), "latest".into()))
        );
        for name in ["docker.io/library/postgres:16", "docker.io/postgres:16"] {
            assert_eq!(parse_oci_ref(name), Some(("registry-1.docker.io".into(), "library/postgres".into(), "16".into())));
        }
        assert_eq!(
            parse_bearer_challenge(r#"Bearer realm="https://ghcr.io/token",service="ghcr.io",scope="repository:ublue-os/bazzite:pull""#),
            Some(("https://ghcr.io/token".into(), Some("ghcr.io".into()), Some("repository:ublue-os/bazzite:pull".into())))
        );
    }
}
