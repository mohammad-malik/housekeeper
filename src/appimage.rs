//! Read an AppImage's name, version and update source without running it.
//! An AppImage is an ELF stub plus a squashfs image, which `7z` can list and read.

use crate::util::run_bytes;
use std::path::Path;

#[derive(Default, Debug)]
pub struct Info {
    pub name: Option<String>,
    pub version: Option<String>,
    /// "owner/repo" from electron-builder's app-update.yml.
    pub github: Option<String>,
    /// The app ships electron-updater, so it updates itself.
    pub self_updates: bool,
}

fn read(path: &Path, inner: &str) -> Option<Vec<u8>> {
    let p = path.to_str()?;
    run_bytes(60, "7z", &["e", "-so", p, inner]).ok().filter(|b| !b.is_empty())
}

/// Does a file inside the AppImage contain `needle`?
pub fn contains(path: &Path, inner: &str, needle: &[u8]) -> bool {
    !needle.is_empty() && read(path, inner).is_some_and(|data| data.windows(needle.len()).any(|w| w == needle))
}

pub fn inspect(path: &Path) -> Info {
    let mut info = Info::default();
    let Some(p) = path.to_str() else { return info };
    let listing = match run_bytes(60, "7z", &["l", "-slt", p]) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(_) => return info,
    };
    let files: Vec<&str> = listing.lines().filter_map(|l| l.strip_prefix("Path = ")).collect();

    // 1. The top-level .desktop file: display name and, sometimes, X-AppImage-Version.
    if let Some(desktop) = files.iter().find(|f| f.ends_with(".desktop") && !f.contains('/')) {
        if let Some(text) = read(path, desktop) {
            let text = String::from_utf8_lossy(&text);
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("Name=") {
                    info.name.get_or_insert_with(|| v.trim().to_string());
                }
                if let Some(v) = line.strip_prefix("X-AppImage-Version=") {
                    info.version = Some(v.trim().to_string());
                }
            }
        }
    }

    // 2. Electron apps: update source in app-update.yml, version in app.asar's package.json.
    if files.contains(&"resources/app-update.yml") {
        if let Some(yml) = read(path, "resources/app-update.yml") {
            let yml = String::from_utf8_lossy(&yml);
            let field = |key: &str| {
                yml.lines()
                    .find_map(|l| l.strip_prefix(key).map(|v| v.trim().trim_matches(['"', '\'']).to_string()))
            };
            if field("provider:").as_deref() == Some("github") {
                if let (Some(o), Some(r)) = (field("owner:"), field("repo:")) {
                    info.github = Some(format!("{o}/{r}"));
                }
            }
            info.self_updates = true;
        }
    }
    if info.version.is_none() && files.contains(&"resources/app.asar") {
        if let Some(asar) = read(path, "resources/app.asar") {
            info.version = asar_version(&asar);
        }
    }

    // 3. Fall back to a version in the file name, e.g. "DemoApp-0.2.50-linux-x64.AppImage".
    if info.version.is_none() {
        info.version = path.file_name().and_then(|n| version_in_name(&n.to_string_lossy()));
    }
    info
}

/// Read the top-level package.json version from an Electron .asar archive.
/// Layout: [4: 4][4: header size][4: payload size][4: JSON length][JSON...]; file data starts at 8 + header size.
fn asar_version(asar: &[u8]) -> Option<String> {
    let u32_at = |i: usize| Some(u32::from_le_bytes(asar.get(i..i + 4)?.try_into().ok()?) as usize);
    let header_size = u32_at(4)?;
    let json_len = u32_at(12)?;
    let header: serde_json::Value = serde_json::from_slice(asar.get(16..16 + json_len)?).ok()?;
    let entry = header.pointer("/files/package.json")?;
    let offset: usize = entry.get("offset")?.as_str()?.parse().ok()?;
    let size = entry.get("size")?.as_u64()? as usize;
    let start = 8 + header_size + offset;
    let pkg: serde_json::Value = serde_json::from_slice(asar.get(start..start + size)?).ok()?;
    pkg.get("version")?.as_str().map(str::to_string)
}

/// Find a dotted version such as 1.2.3 between separators in a file name.
pub fn version_in_name(name: &str) -> Option<String> {
    name.split(['-', '_', ' '])
        .map(|part| part.trim_start_matches(['v', 'V']))
        .map(|part| part.trim_end_matches(".AppImage").trim_end_matches(".appimage"))
        .find(|part| {
            part.contains('.')
                && part.split('.').all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        })
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::version_in_name;

    #[test]
    fn finds_versions_in_names() {
        assert_eq!(version_in_name("DemoApp-0.2.50-linux-x64.AppImage").as_deref(), Some("0.2.50"));
        assert_eq!(version_in_name("demomusic-0.18.0-x86_64.AppImage").as_deref(), Some("0.18.0"));
        assert_eq!(version_in_name("DemoLauncher_v0.2.4_linux.AppImage").as_deref(), Some("0.2.4"));
        assert_eq!(version_in_name("T3-Code-x86_64.AppImage"), None);
    }
}
