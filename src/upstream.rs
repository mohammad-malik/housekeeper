//! Where new versions are published: GitHub releases, JSON manifests and RPM repositories.

use crate::util::{compare, fetch, fetch_json, pipe};

pub struct Release {
    pub version: String,
    pub page: String,
    /// (file name, download URL)
    pub assets: Vec<(String, String)>,
}

/// Latest non-draft, non-prerelease GitHub release of "owner/repo".
pub fn github(repo: &str) -> Result<Release, String> {
    let v = fetch_json(&format!("https://api.github.com/repos/{repo}/releases/latest"))?;
    let tag = v["tag_name"].as_str().ok_or("GitHub release has no tag")?;
    let assets = v["assets"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| Some((x["name"].as_str()?.to_string(), x["browser_download_url"].as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    Ok(Release {
        version: crate::util::clean(tag),
        page: v["html_url"].as_str().unwrap_or_default().to_string(),
        assets,
    })
}

/// A string at a JSON pointer such as "/distros/linux-x86_64/version".
pub fn json(url: &str, pointer: &str) -> Result<String, String> {
    let v = fetch_json(url)?;
    match v.pointer(pointer) {
        Some(serde_json::Value::String(s)) => Ok(s.clone()),
        Some(other) => Ok(other.to_string()),
        None => Err(format!("{pointer} not found in {url}")),
    }
}

/// Newest version of `name` in an RPM repository (reads repodata/primary.xml).
pub fn rpm_repo(base: &str, name: &str) -> Result<String, String> {
    let base = base.replace("$basearch", std::env::consts::ARCH).trim_end_matches('/').to_string();
    let repomd = String::from_utf8_lossy(&fetch(&format!("{base}/repodata/repomd.xml"))?).into_owned();
    let primary = repomd.split("<data type=\"primary\">").nth(1).ok_or("repomd.xml lists no primary data")?;
    let href = attr(primary, "location", "href").ok_or("repomd.xml has no primary location")?;
    let raw = fetch(&format!("{base}/{href}"))?;
    let xml = if href.ends_with(".gz") {
        pipe("gzip", &["-dc"], raw)?
    } else if href.ends_with(".zst") {
        pipe("zstd", &["-dc"], raw)?
    } else if href.ends_with(".xz") {
        pipe("xz", &["-dc"], raw)?
    } else {
        raw
    };
    let xml = String::from_utf8_lossy(&xml);
    let wanted = format!("<name>{name}</name>");
    xml.split("<package ")
        .filter(|p| p.contains(&wanted))
        .filter_map(|p| attr(p, "version", "ver"))
        .max_by(|a, b| compare(a, b).unwrap_or(std::cmp::Ordering::Equal))
        .ok_or_else(|| format!("{name} not found in {base}"))
}

/// Value of `key="..."` on the first `<tag ...>` in `xml`.
fn attr(xml: &str, tag: &str, key: &str) -> Option<String> {
    let start = xml.find(&format!("<{tag} "))?;
    let element = &xml[start..start + xml[start..].find('>')?];
    let needle = format!("{key}=\"");
    let from = element.find(&needle)? + needle.len();
    Some(element[from..from + element[from..].find('"')?].to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_attributes() {
        let xml = r#"<package type="rpm"><name>warp</name><version epoch="0" ver="v0.2026" rel="1"/></package>"#;
        assert_eq!(super::attr(xml, "version", "ver").as_deref(), Some("v0.2026"));
    }
}
