//! Where new versions are published: GitHub releases, JSON manifests and RPM repositories.

use crate::util::{fetch, fetch_json, final_url, pipe, rpm_compare, strip_v};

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

fn github_page(repo: &str) -> Result<Release, String> {
    let page = final_url(&format!("https://github.com/{repo}/releases/latest"))?;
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
    let v = fetch_json(&format!("https://api.github.com/repos/{repo}/releases/latest"))?;
    let tag = v["tag_name"].as_str().filter(|t| !t.trim().is_empty()).ok_or("GitHub release has no tag")?;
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
/// Follows the `releases/latest` redirect (also through repo renames), which GitHub's
/// hourly API limit doesn't cover, and only asks the API if that gives no answer.
pub fn github_latest(repo: &str) -> Result<(String, String), String> {
    let none = || format!("{repo} has no published release on GitHub");
    match final_url(&format!("https://github.com/{repo}/releases/latest")) {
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
    let v = fetch_json(url)?;
    match v.pointer(pointer) {
        Some(serde_json::Value::String(s)) if !s.trim().is_empty() => Ok(s.trim().to_string()),
        Some(serde_json::Value::Number(n)) => Ok(n.to_string()),
        Some(other) => Err(format!("{pointer} in {url} is {other}, not a version")),
        None => Err(format!("{pointer} not found in {url}")),
    }
}

/// Newest "[epoch:]version-release" of `name` for this machine's CPU in an RPM repository
/// (reads repodata/primary.xml).
pub fn rpm_repo(base: &str, name: &str) -> Result<String, String> {
    let base = base.replace("$basearch", std::env::consts::ARCH).trim_end_matches('/').to_string();
    let repomd = String::from_utf8_lossy(&fetch(&format!("{base}/repodata/repomd.xml"))?).into_owned();
    let href = primary_href(&repomd).ok_or("repomd.xml lists no primary data")?;
    let raw = fetch(&format!("{base}/{href}"))?;
    let xml = match href.rsplit('.').next() {
        Some("gz") => pipe("gzip", raw)?,
        Some("zst") => pipe("zstd", raw)?,
        Some("xz") => pipe("xz", raw)?,
        Some("bz2") => pipe("bzip2", raw)?,
        _ => raw,
    };
    newest_in_primary(&String::from_utf8_lossy(&xml), name, std::env::consts::ARCH)
        .ok_or_else(|| format!("{name} for {} not found in {base}", std::env::consts::ARCH))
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
    fn reads_attributes() {
        let xml = r#"<package type="rpm"><name>warp</name><version epoch="0" ver="v0.2026" rel="1"/></package>"#;
        assert_eq!(attr(xml, "version", "ver").as_deref(), Some("v0.2026"));
        // `ver="` must not match inside `server="`.
        let xml = r#"<version server="x" ver="1.0" rel="1"/>"#;
        assert_eq!(attr(xml, "version", "ver").as_deref(), Some("1.0"));
    }

    #[test]
    fn picks_newest_for_this_arch() {
        let xml = r#"<metadata>
<package type="rpm"><name>warp-terminal</name><arch>aarch64</arch><version epoch="0" ver="0.2026.12.09" rel="1"/></package>
<package type="rpm"><name>warp-terminal</name><arch>x86_64</arch><version epoch="0" ver="0.2026.12.02" rel="1"/></package>
<package type="rpm"><name>warp-terminal</name><arch>x86_64</arch><version epoch="0" ver="0.2026.12.02" rel="2"/></package>
<package type="rpm"><name>warp-terminal-preview</name><arch>x86_64</arch><version epoch="0" ver="9.9" rel="1"/></package>
</metadata>"#;
        assert_eq!(newest_in_primary(xml, "warp-terminal", "x86_64").as_deref(), Some("0.2026.12.02-2"));
        assert_eq!(newest_in_primary(xml, "warp-terminal", "aarch64").as_deref(), Some("0.2026.12.09-1"));
        assert_eq!(newest_in_primary(xml, "chatgpt", "x86_64"), None);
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
        assert_eq!(raw_tag("https://github.com/demoapps/demomusic/releases/tag/v0.18.0"), Some("v0.18.0"));
        assert_eq!(raw_tag("https://github.com/o/r/releases/tag/v1.2%2Bb3?x=1"), Some("v1.2%2Bb3"));
        assert_eq!(decode("v1.2%2Bb3"), "v1.2+b3");
        assert_eq!(raw_tag("https://github.com/o/r/releases"), None);
        assert_eq!(raw_tag(""), None);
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
}
