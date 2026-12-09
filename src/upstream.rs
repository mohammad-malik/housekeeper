//! Where new versions are published: GitHub releases, JSON manifests and RPM repositories.

use crate::util::{clean, compare, fetch, fetch_json, pipe, redirect_target};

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
/// Uses the API; if its hourly limit is hit, reads the public release page instead
/// (which lists the files but not their checksums).
pub fn github(repo: &str) -> Result<Release, String> {
    match github_api(repo) {
        Err(e) if e.starts_with("GitHub's hourly limit") => github_page(repo).map_err(|_| e),
        r => r,
    }
}

fn github_page(repo: &str) -> Result<Release, String> {
    let to = redirect_target(&format!("https://github.com/{repo}/releases/latest"))?;
    let tag = tag_from_redirect(&to).ok_or_else(|| format!("{repo} has no published release on GitHub"))?;
    let html = fetch(&format!("https://github.com/{repo}/releases/expanded_assets/{tag}"))?;
    let raw_tag = to.split_once("/releases/tag/").map(|(_, t)| t).unwrap_or(&tag);
    let assets = page_assets(&String::from_utf8_lossy(&html), repo, raw_tag);
    Ok(Release { version: clean(&tag), page: to.clone(), assets })
}

/// Download links on a release's "expanded_assets" page.
fn page_assets(html: &str, repo: &str, raw_tag: &str) -> Vec<Asset> {
    let prefix = format!("href=\"/{repo}/releases/download/{raw_tag}/");
    let mut out: Vec<Asset> = vec![];
    for chunk in html.split(&prefix).skip(1) {
        let Some(file) = chunk.split('"').next().filter(|f| !f.is_empty() && !f.contains('/')) else { continue };
        let name = tag_from_redirect(&format!("/releases/tag/{file}")).unwrap_or_else(|| file.to_string());
        if out.iter().all(|a| a.name != name) {
            let url = format!("https://github.com/{repo}/releases/download/{raw_tag}/{file}");
            out.push(Asset { name, url, sha256: None });
        }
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
    Ok(Release { version: clean(tag), page: v["html_url"].as_str().unwrap_or_default().to_string(), assets })
}

/// Latest release version and page of "owner/repo", for checks.
/// Reads the `releases/latest` redirect, which GitHub's hourly API limit doesn't cover,
/// and only falls back to the API if that fails.
pub fn github_latest(repo: &str) -> Result<(String, String), String> {
    let page = format!("https://github.com/{repo}/releases/latest");
    match redirect_target(&page).map(|to| tag_from_redirect(&to)) {
        Ok(Some(tag)) => Ok((clean(&tag), format!("https://github.com/{repo}/releases/tag/{tag}"))),
        Ok(None) => Err(format!("{repo} has no published release on GitHub")),
        Err(_) => github_api(repo).map(|r| (r.version, r.page)),
    }
}

/// "https://github.com/o/r/releases/tag/v1.2%2B3" -> "v1.2+3".
fn tag_from_redirect(url: &str) -> Option<String> {
    let raw = url.split_once("/releases/tag/")?.1.split(['?', '#']).next()?;
    let bytes = raw.as_bytes();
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
    String::from_utf8(out).ok().filter(|t| !t.is_empty())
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
        .max_by(|a, b| compare(a, b).unwrap_or(std::cmp::Ordering::Equal))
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
<a href="/o/r/releases/download/v1.1.3/App-x86_64.AppImage">x</a><a href="/o/r/releases/download/v1.1.3/App-x86_64.AppImage">"#;
        let assets = page_assets(html, "o/r", "v1.1.3");
        let names: Vec<&str> = assets.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["r-v1.1.3.tar.gz", "App-x86_64.AppImage"]);
        assert_eq!(assets[1].url, "https://github.com/o/r/releases/download/v1.1.3/App-x86_64.AppImage");
        assert!(assets[1].sha256.is_none());
    }

    #[test]
    fn reads_tags_from_redirects() {
        assert_eq!(
            tag_from_redirect("https://github.com/demoapps/demomusic/releases/tag/v0.18.0").as_deref(),
            Some("v0.18.0")
        );
        assert_eq!(tag_from_redirect("https://github.com/o/r/releases/tag/v1.2%2Bb3").as_deref(), Some("v1.2+b3"));
        assert_eq!(tag_from_redirect("https://github.com/o/r/releases"), None);
        assert_eq!(tag_from_redirect(""), None);
    }
}
