//! Read an AppImage's name, version and update source without running it.
//! An AppImage is an ELF stub plus a squashfs image, which `7z` can list and read.

use crate::util::{have, run_bytes};
use std::path::Path;

#[derive(Default, Debug)]
pub struct Info {
    pub name: Option<String>,
    pub version: Option<String>,
    /// The version came only from the file name, which a replaced file may not update.
    pub version_from_name: bool,
    /// "owner/repo" from electron-builder's app-update.yml.
    pub github: Option<String>,
    /// The app ships electron-updater, so it updates itself.
    pub self_updates: bool,
    /// Why the AppImage couldn't be read, if it couldn't.
    pub error: Option<String>,
}

fn read(path: &Path, inner: &str) -> Result<Vec<u8>, String> {
    if !have("7z") {
        return Err("7z isn't installed, so upcheck can't look inside AppImages".into());
    }
    let p = path.to_str().ok_or("path is not valid UTF-8")?;
    let data = run_bytes(60, "7z", &["e", "-so", p, inner])?;
    if data.is_empty() {
        return Err(format!("{inner} not found in {}", path.display()));
    }
    Ok(data)
}

/// Read every file in the image to prove it is whole. Run on a download before it is installed:
/// a cut-off or corrupted file can still start like an AppImage.
pub fn validate(path: &Path) -> Result<(), String> {
    if !have("7z") {
        return Err("7z isn't installed, so upcheck can't check the download".into());
    }
    // A timeout or a 7z that won't start says nothing about the file; anything else means it's damaged.
    let damaged = |e: String| if e.contains("took longer") || e.starts_with("could not start") { e } else { format!("the download is damaged: {e}") };
    list(path).map_err(damaged).map_err(|e| if e.contains("took longer") { format!("checking the download: {e}") } else { e })?;
    let p = path.to_str().ok_or("path is not valid UTF-8")?;
    // `run_raw` reports a timeout or a 7z that won't start itself.
    match crate::util::run_raw(600, "7z", &["t", p]).map_err(|e| format!("checking the download: {e}"))? {
        out if out.status.success() => Ok(()),
        _ => Err("the download is damaged: its files don't read back whole".into()),
    }
}

/// Does a file inside the AppImage contain `version` as a whole version string
/// (so "0.31.0" doesn't match "10.31.0" or "0.31.01")? With `exact`, `version` is a build ID
/// that must stand alone ("…-abc" doesn't match "…-abcd"). `Err` if the file can't be read.
pub fn contains(path: &Path, inner: &str, version: &str, exact: bool) -> Result<bool, String> {
    let listing = list(path)?;
    let files = entries(&listing);
    let inner = inner.trim_start_matches('/');
    if !files.iter().any(|e| e.path == inner) {
        return Err(format!("{inner} not found in {}", path.display()));
    }
    // Follow symlinks (usr/bin/app -> ../lib/app/app) to the real file.
    let data = read_following(path, &files, inner).ok_or_else(|| format!("couldn't read {inner} in {}", path.display()))?;
    let needle = version.as_bytes();
    Ok(if exact { contains_build(&data, needle) } else { contains_version(&data, needle) })
}

/// A build ID as a whole token: no letter, digit or joined-on part right before or after it
/// (a leading "v" is allowed).
fn contains_build(data: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > data.len() {
        return false;
    }
    let word = |b: Option<&u8>| b.is_some_and(u8::is_ascii_alphanumeric);
    let joint = |b: Option<&u8>| b.is_some_and(|c| b"-_.+~".contains(c));
    (0..=data.len() - needle.len()).any(|i| {
        if &data[i..i + needle.len()] != needle {
            return false;
        }
        let at = |j: Option<usize>| j.and_then(|j| data.get(j));
        let mut start = i;
        if matches!(at(i.checked_sub(1)), Some(b'v' | b'V')) && !word(at(i.checked_sub(2))) {
            start = i - 1;
        }
        let before = at(start.checked_sub(1));
        let before_ok = !word(before) && !(joint(before) && word(at(start.checked_sub(2))));
        let end = i + needle.len();
        let after = data.get(end);
        let after_ok = !word(after) && !(joint(after) && word(data.get(end + 1)));
        before_ok && after_ok
    })
}

fn contains_version(data: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > data.len() {
        return false;
    }
    let digit = |b: Option<&u8>| b.is_some_and(u8::is_ascii_digit);
    (0..=data.len() - needle.len()).any(|i| {
        if &data[i..i + needle.len()] != needle {
            return false;
        }
        let before = i.checked_sub(1).map(|j| &data[j]);
        let after = data.get(i + needle.len());
        let before_ok = !(digit(before) || (before == Some(&b'.') && digit(i.checked_sub(2).map(|j| &data[j]))));
        let next = data.get(i + needle.len() + 1);
        // Not followed by more version: "0.31.0" must not match "0.31.0.2" or "0.31.0-beta.1".
        // A pre-release word right after (attached or after - / ~): "2.0rc1", "2.0-beta.1".
        let is_pre = |at: usize| {
            let tail = data.get(at..).unwrap_or_default();
            ["alpha", "beta", "rc", "pre", "dev", "preview", "nightly", "canary"]
                .iter()
                .any(|w| tail.len() >= w.len() && tail[..w.len()].eq_ignore_ascii_case(w.as_bytes()))
        };
        let end = i + needle.len();
        let after_ok = !(digit(after)
            || (after == Some(&b'.') && digit(next))
            || is_pre(end)
            || (matches!(after, Some(b'-' | b'~')) && is_pre(end + 1)));
        before_ok && after_ok
    })
}

/// One entry of `7z l -slt`.
struct Entry<'a> {
    path: &'a str,
    symlink: bool,
}

/// 7z's listing of the files in an AppImage. A damaged or cut-off file can make 7z find
/// some other small archive inside it, so only an AppImage's own image counts as read.
fn list(path: &Path) -> Result<String, String> {
    let p = path.to_str().ok_or("path is not valid UTF-8")?;
    if !have("7z") {
        return Err("7z isn't installed, so upcheck can't look inside AppImages".into());
    }
    let listing = String::from_utf8_lossy(&run_bytes(60, "7z", &["l", "-slt", p])?).into_owned();
    image_type_ok(&listing)?;
    Ok(listing)
}

/// AppImages hold a SquashFS image (type 2) or an ISO 9660 one (type 1).
fn image_type_ok(listing: &str) -> Result<(), String> {
    let kind = listing.lines().find_map(|l| l.strip_prefix("Type = ")).unwrap_or("nothing").trim();
    if ["squashfs", "iso"].iter().any(|k| kind.to_lowercase().starts_with(k)) {
        Ok(())
    } else {
        Err(format!("it holds no AppImage image (7z found {kind}), so it may be damaged or incomplete"))
    }
}

fn entries(listing: &str) -> Vec<Entry<'_>> {
    let mut out: Vec<Entry> = vec![];
    for line in listing.lines() {
        if let Some(p) = line.strip_prefix("Path = ") {
            out.push(Entry { path: p, symlink: false });
        } else if let (Some(mode), Some(last)) = (line.strip_prefix("Mode = "), out.last_mut()) {
            last.symlink = mode.starts_with('l');
        }
    }
    out
}

/// Read a file inside the image, following symlinks (squashfs stores a link's target as its content).
fn read_following(path: &Path, files: &[Entry], inner: &str) -> Option<Vec<u8>> {
    let mut name = inner.to_string();
    for _ in 0..4 {
        let entry = files.iter().find(|e| e.path == name)?;
        let data = read(path, &name).ok()?;
        if !entry.symlink {
            return Some(data);
        }
        let target = String::from_utf8_lossy(&data).trim().to_string();
        let dir = name.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        name = resolve(dir, &target)?;
    }
    None
}

/// Join a symlink target onto the link's folder, inside the image.
fn resolve(dir: &str, target: &str) -> Option<String> {
    let mut parts: Vec<&str> =
        if target.starts_with('/') { vec![] } else { dir.split('/').filter(|s| !s.is_empty()).collect() };
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The AppImage's icon file, without running it: `.DirIcon` (usually a link to the real icon),
/// else the top-level icon its .desktop file names, else any top-level PNG or SVG.
/// `Err` when the AppImage couldn't be read at all (no 7z, a timeout, a damaged file).
pub fn icon(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let listing = list(path)?;
    let files = entries(&listing);
    let top = |e: &&Entry| !e.path.contains('/');
    if let Some(data) = read_following(path, &files, ".DirIcon") {
        return Ok(Some(data));
    }
    let named = files
        .iter()
        .filter(top)
        .find(|e| e.path.ends_with(".desktop"))
        .and_then(|d| read_following(path, &files, d.path))
        .and_then(|t| crate::icons::desktop_value(&String::from_utf8_lossy(&t), "Icon"));
    let mut candidates: Vec<String> = vec![];
    if let Some(n) = named {
        candidates.extend([format!("{n}.png"), format!("{n}.svg"), n]);
    }
    candidates.extend(files.iter().filter(top).map(|e| e.path).filter(|p| p.ends_with(".png") || p.ends_with(".svg")).map(str::to_string));
    Ok(candidates.iter().find_map(|c| read_following(path, &files, c)))
}

/// `Name` and `X-AppImage-Version` from the `[Desktop Entry]` group of a .desktop file.
fn desktop_fields(text: &str) -> (Option<String>, Option<String>) {
    let (mut name, mut version) = (None, None);
    let mut in_entry = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "Name" if name.is_none() => name = Some(value.to_string()),
            "X-AppImage-Version" => version = Some(value.to_string()),
            _ => {}
        }
    }
    (name, version)
}

pub fn inspect(path: &Path) -> Info {
    let mut info = Info::default();
    let listing = match list(path) {
        Ok(l) => l,
        Err(e) => {
            info.error = Some(e);
            info.version = name_version(path);
            info.version_from_name = info.version.is_some();
            return info;
        }
    };
    let files = entries(&listing);
    let has = |p: &str| files.iter().any(|e| e.path == p);

    // 1. The top-level .desktop file: display name and, sometimes, X-AppImage-Version.
    if let Some(desktop) = files.iter().find(|e| e.path.ends_with(".desktop") && !e.path.contains('/')) {
        if let Some(text) = read_following(path, &files, desktop.path) {
            let (name, version) = desktop_fields(&String::from_utf8_lossy(&text));
            info.name = name;
            info.version = version;
        }
    }

    // 2. Electron apps: update source in app-update.yml, version in app.asar's package.json.
    if has("resources/app-update.yml") {
        if let Some(yml) = read_following(path, &files, "resources/app-update.yml") {
            let yml = String::from_utf8_lossy(&yml);
            let field = |key: &str| {
                yml.lines()
                    .find_map(|l| l.trim().strip_prefix(key).map(|v| v.trim().trim_matches(['"', '\'']).to_string()))
                    .filter(|v| !v.is_empty())
            };
            if field("provider:").as_deref() == Some("github") {
                if let (Some(o), Some(r)) = (field("owner:"), field("repo:")) {
                    info.github = Some(format!("{o}/{r}"));
                }
            }
            info.self_updates = true;
        }
    }
    if info.version.is_none() && has("resources/app.asar") {
        if let Some(asar) = read_following(path, &files, "resources/app.asar") {
            info.version = asar_version(&asar);
        }
    }

    // 3. Fall back to a version in the file name, e.g. "DemoApp-0.2.50-linux-x64.AppImage".
    if info.version.is_none() {
        info.version = name_version(path);
        info.version_from_name = info.version.is_some();
    }
    info
}

fn name_version(path: &Path) -> Option<String> {
    path.file_name().and_then(|n| version_in_name(&n.to_string_lossy()))
}

/// Read the top-level package.json version from an Electron .asar archive.
/// Layout: [4: 4][4: header size][4: payload size][4: JSON length][JSON...]; file data starts at 8 + header size.
fn asar_version(asar: &[u8]) -> Option<String> {
    let u32_at = |i: usize| Some(u32::from_le_bytes(asar.get(i..i.checked_add(4)?)?.try_into().ok()?) as usize);
    let header_size = u32_at(4)?;
    let json_len = u32_at(12)?;
    let header: serde_json::Value = serde_json::from_slice(asar.get(16..16usize.checked_add(json_len)?)?).ok()?;
    let entry = header.pointer("/files/package.json")?;
    let offset: usize = entry.get("offset")?.as_str()?.parse().ok()?;
    let size = usize::try_from(entry.get("size")?.as_u64()?).ok()?;
    let start = 8usize.checked_add(header_size)?.checked_add(offset)?;
    let pkg: serde_json::Value = serde_json::from_slice(asar.get(start..start.checked_add(size)?)?).ok()?;
    pkg.get("version")?.as_str().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string)
}

/// Find a dotted version such as 1.2.3 between separators in a file name.
pub fn version_in_name(name: &str) -> Option<String> {
    name.split(['-', '_', ' '])
        .map(|part| part.trim_start_matches(['v', 'V']))
        .map(|part| part.trim_end_matches(".AppImage").trim_end_matches(".appimage"))
        .find(|part| {
            part.contains('.') && part.split('.').all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        })
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_versions_in_names() {
        assert_eq!(version_in_name("DemoApp-0.2.50-linux-x64.AppImage").as_deref(), Some("0.2.50"));
        assert_eq!(version_in_name("demomusic-0.18.0-x86_64.AppImage").as_deref(), Some("0.18.0"));
        assert_eq!(version_in_name("DemoLauncher_v0.2.4_linux.AppImage").as_deref(), Some("0.2.4"));
        assert_eq!(version_in_name("T3-Code-x86_64.AppImage"), None);
    }

    #[test]
    fn matches_whole_versions_only() {
        assert!(contains_version(b"demopalette v0.31.0 (commit abc)", b"0.31.0"));
        assert!(contains_version(b"0.31.0", b"0.31.0"));
        assert!(!contains_version(b"v10.31.0 ", b"0.31.0"));
        assert!(!contains_version(b"v0.31.01 ", b"0.31.0"));
        assert!(!contains_version(b"v0.31.0.2 ", b"0.31.0"));
        assert!(!contains_version(b"1.0.31.0 ", b"0.31.0"));
        assert!(!contains_version(b"v2.0-beta.1 ", b"2.0"));
        assert!(!contains_version(b"v2.0~rc1 ", b"2.0"));
        assert!(!contains_version(b"v2.0rc1 ", b"2.0"));
        assert!(contains_version(b"v2.0-x86_64", b"2.0"));
        assert!(!contains_version(b"v2.0-RC1", b"2.0"));
        assert!(contains_version(b"v2.0-1 ", b"2.0"));
        assert!(contains_version(b"0.131.0+g4f9ec1e\0", b"0.131.0+g4f9ec1e"));
        assert!(!contains_version(b"x", b""));
    }

    #[test]
    fn matches_whole_build_ids_only() {
        assert!(contains_build(b"build v2026.12.09-abc\0", b"2026.12.09-abc"));
        assert!(contains_build(b"2026.12.09-abc", b"2026.12.09-abc"));
        assert!(!contains_build(b"2026.12.09-abcd", b"2026.12.09-abc"));
        assert!(!contains_build(b"2026.12.09-abc-2", b"2026.12.09-abc"));
        assert!(!contains_build(b"x2026.12.09-abc", b"2026.12.09-abc"));
        assert!(!contains_build(b"1-2026.12.09-abc", b"2026.12.09-abc"));
    }

    #[test]
    fn only_appimage_images_count() {
        assert!(image_type_ok("Path = /x\nType = SquashFS\n").is_ok());
        assert!(image_type_ok("Path = /x\nType = Iso\n").is_ok());
        assert!(image_type_ok("Path = /x\nType = zstd\nWARNINGS:\n").is_err());
        assert!(image_type_ok("").is_err());
    }

    #[test]
    fn reads_symlinks_in_listing() {
        let listing = "Path = epic.desktop\nFolder = -\nMode = lrwxrwxrwx\n\nPath = epic.png\nMode = -rw-r--r--\n";
        let e = entries(listing);
        assert_eq!(e.len(), 2);
        assert!(e[0].symlink && !e[1].symlink);
        assert_eq!(resolve("", "usr/share/applications/epic.desktop").as_deref(), Some("usr/share/applications/epic.desktop"));
        assert_eq!(resolve("usr/bin", "../lib/x").as_deref(), Some("usr/lib/x"));
        assert_eq!(resolve("", "/usr/x").as_deref(), Some("usr/x"));
        assert_eq!(resolve("", "../x"), None);
    }

    #[test]
    fn reads_desktop_entry_only() {
        let text = "[Desktop Entry]\nName=DemoPalette\nName[de]=X\nX-AppImage-Version=\n[Desktop Action new]\nName=New window\n";
        assert_eq!(desktop_fields(text), (Some("DemoPalette".into()), None));
        let text = "[Desktop Entry]\nName = Epic\nX-AppImage-Version=1.2.3\n";
        assert_eq!(desktop_fields(text), (Some("Epic".into()), Some("1.2.3".into())));
    }
}
