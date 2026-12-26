//! Read an AppImage's name, version and update source without running it.
//! An AppImage is an ELF stub plus a squashfs image, which `7z` can list and read.

use crate::util::{fnv1a, have, run_bytes, write_cache_atomic};
use memchr::memmem;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct Info {
    pub name: Option<String>,
    pub version: Option<String>,
    /// The version came only from the file name, which a replaced file may not update.
    pub version_from_name: bool,
    /// "owner/repo" from electron-builder's app-update.yml.
    pub github: Option<String>,
    /// The app ships electron-updater, so it updates itself.
    pub self_updates: bool,
    /// Why the AppImage couldn't be read, if it couldn't. Never cached.
    #[serde(skip)]
    pub error: Option<String>,
}

// ── Disk cache ────────────────────────────────────────────────────────────────
// What 7z found in an AppImage, kept per file until its size or modified time changes,
// so a later check reads one small JSON file instead of running 7z.

/// One AppImage's cache file.
#[derive(Default, Serialize, Deserialize)]
struct Cached {
    /// The AppImage's canonical path, so a hash collision can't hand back another file's answers.
    path: PathBuf,
    size: u64,
    /// Modified time in nanoseconds since 1970, so a same-second replacement still counts as new.
    modified: u64,
    /// `None` until `inspect` has read the file; `contains` may have filled in its part first.
    info: Option<Info>,
    /// `contains` answers by `contains_key`.
    contains: HashMap<String, Search>,
}

/// The file as it is now: canonical path, size and modified time.
fn fingerprint(path: &Path) -> Option<(PathBuf, u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    Some((canonical, meta.len(), u64::try_from(modified).ok()?))
}

/// One cache file per AppImage path; a changed file overwrites it rather than adding another.
fn cache_file(dir: &Path, canonical: &Path) -> PathBuf {
    dir.join(format!("{:016x}.json", fnv1a(canonical.as_os_str().as_encoded_bytes())))
}

fn contains_key(inner: &str, version: &str, exact: bool) -> String {
    format!("{inner}\0{version}\0{exact}")
}

/// Held while a cache file is read or rewritten, so two checks at once don't drop each other's answers.
static CACHE_LOCK: Mutex<()> = Mutex::new(());

/// The cache entry, if it describes the file as it is now (`print` from `fingerprint`).
fn load(dir: &Path, print: &(PathBuf, u64, u64)) -> Option<Cached> {
    let _guard = CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let data = std::fs::read(cache_file(dir, &print.0)).ok()?;
    let cached: Cached = serde_json::from_slice(&data).ok()?;
    (cached.path == print.0 && cached.size == print.1 && cached.modified == print.2).then_some(cached)
}

/// Change the entry for the file as it was when it was read (`print`). An entry for an older
/// version of the file is dropped. Best-effort: a cache that can't be written only costs speed.
fn update(dir: &Path, print: &(PathBuf, u64, u64), change: impl FnOnce(&mut Cached)) {
    let _guard = CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let file = cache_file(dir, &print.0);
    let mut cached = std::fs::read(&file)
        .ok()
        .and_then(|d| serde_json::from_slice::<Cached>(&d).ok())
        .filter(|c| c.path == print.0 && c.size == print.1 && c.modified == print.2)
        .unwrap_or_else(|| Cached { path: print.0.clone(), size: print.1, modified: print.2, ..Default::default() });
    change(&mut cached);
    if let Ok(json) = serde_json::to_vec(&cached) {
        let _ = write_cache_atomic(&file, &json);
    }
}

fn cache_dir() -> PathBuf {
    crate::config::cache_dir().join("appimage")
}

fn read(path: &Path, inner: &str) -> Result<Vec<u8>, String> {
    if !have("7z") {
        return Err("7z isn't installed, so Housekeeper can't look inside AppImages".into());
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
        return Err("7z isn't installed, so Housekeeper can't check the download".into());
    }
    let p = path.to_str().ok_or("path is not valid UTF-8")?;
    // One pass: `7z t` names the archive type it found (as `7z l` does) and reads every file back.
    // A timeout or a 7z that won't start says nothing about the file; anything else means it's damaged.
    let out = crate::util::run_raw(600, "7z", &["t", p]).map_err(|e| format!("checking the download: {e}"))?;
    image_type_ok(&String::from_utf8_lossy(&out.stdout)).map_err(|e| format!("the download is damaged: {e}"))?;
    if out.status.success() { Ok(()) } else { Err("the download is damaged: its files don't read back whole".into()) }
}

/// Does a file inside the AppImage contain `version` as a whole version string
/// (so "0.31.0" doesn't match "10.31.0" or "0.31.01")? With `exact`, `version` is a build ID
/// that must stand alone ("…-abc" doesn't match "…-abcd"). `Err` if the file can't be read.
/// Answers are cached on disk until the AppImage changes; errors aren't.
/// What `contains` found: whether `inner` holds the version, and if not, a version shaped
/// like it that it does hold (the installed one, e.g. "0.131.0+g4f9ec1e" for "0.132.0+g6db2b82").
pub type Search = (bool, Option<String>);

pub fn contains(path: &Path, inner: &str, version: &str, exact: bool) -> Result<Search, String> {
    contains_in(&cache_dir(), path, inner, version, exact, scan)
}

fn contains_in(
    dir: &Path,
    path: &Path,
    inner: &str,
    version: &str,
    exact: bool,
    scan: impl FnOnce(&Path, &str, &str, bool) -> Result<Search, String>,
) -> Result<Search, String> {
    let inner = inner.trim_start_matches('/');
    let key = contains_key(inner, version, exact);
    let Some(print) = fingerprint(path) else { return scan(path, inner, version, exact) };
    if let Some(hit) = load(dir, &print).and_then(|c| c.contains.get(&key).cloned()) {
        return Ok(hit);
    }
    let found = scan(path, inner, version, exact)?;
    update(dir, &print, |c| {
        c.contains.insert(key, found.clone());
    });
    Ok(found)
}

/// Look inside the AppImage with 7z (no cache).
fn scan(path: &Path, inner: &str, version: &str, exact: bool) -> Result<Search, String> {
    let listing = list(path)?;
    let files = entries(&listing);
    if !files.iter().any(|e| e.path == inner) {
        return Err(format!("{inner} not found in {}", path.display()));
    }
    // Follow symlinks (usr/bin/app -> ../lib/app/app) to the real file.
    let data = read_following(path, &files, inner).ok_or_else(|| format!("couldn't read {inner} in {}", path.display()))?;
    let needle = version.as_bytes();
    let found = if exact { contains_build(&data, needle) } else { contains_version(&data, needle) };
    Ok((found, if found { None } else { like(&data, version) }))
}

/// The version in `data` shaped like `latest` ("<numbers>+<letters><hex>", e.g. "0.131.0+g4f9ec1e"),
/// most often seen first. Only build-tagged versions: a bare "1.2.3" could be any library's.
fn like(data: &[u8], latest: &str) -> Option<String> {
    let (base, meta) = latest.split_once('+')?;
    let lead_len = meta.find(|c: char| c.is_ascii_digit()).unwrap_or(meta.len());
    let (lead, hash) = meta.split_at(lead_len);
    let hex = |c: &u8| c.is_ascii_hexdigit() && !c.is_ascii_uppercase();
    if base.is_empty() || !base.bytes().all(|c| c.is_ascii_digit() || c == b'.') || !hash.bytes().all(|c| hex(&c)) || hash.len() < 6 {
        return None;
    }
    let dots = base.matches('.').count();
    let needle = format!("+{lead}");
    let mut seen: Vec<(String, usize)> = Vec::new();
    for i in occurrences(data, needle.as_bytes()) {
        // Back over the numbers, forward over the hash; neither may run into more text.
        let start = data[..i].iter().rposition(|c| !(c.is_ascii_digit() || *c == b'.')).map_or(0, |j| j + 1);
        let tail = i + needle.len();
        let end = data[tail..].iter().position(|c| !hex(c)).map_or(data.len(), |j| tail + j);
        let (b, h) = (&data[start..i], &data[tail..end]);
        let clear = |c: Option<&u8>| !c.is_some_and(u8::is_ascii_alphanumeric);
        let parts_ok = b.first().is_some_and(u8::is_ascii_digit) && b.split(|c| *c == b'.').all(|p| !p.is_empty());
        if !parts_ok || b.iter().filter(|c| **c == b'.').count() != dots || h.len() < 6 || h.len() > 40 || !clear(data.get(end)) {
            continue;
        }
        let v = format!("{}+{lead}{}", String::from_utf8_lossy(b), String::from_utf8_lossy(h));
        match seen.iter_mut().find(|(s, _)| *s == v) {
            Some((_, n)) => *n += 1,
            None => seen.push((v, 1)),
        }
    }
    // Most often seen; the first seen wins a tie.
    seen.into_iter().rev().max_by_key(|(_, n)| *n).map(|(v, _)| v)
}

/// Every place `needle` starts in `data`, overlapping ones included (as a byte-by-byte scan
/// would find them), using memchr's SIMD search. `needle` must not be empty.
fn occurrences<'a>(data: &'a [u8], needle: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    let finder = memmem::Finder::new(needle);
    let mut from = 0;
    std::iter::from_fn(move || {
        let i = from + finder.find(data.get(from..)?)?;
        from = i + 1;
        Some(i)
    })
}

/// A build ID as a whole token: no letter, digit or joined-on part right before or after it
/// (a leading "v" is allowed).
fn contains_build(data: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > data.len() {
        return false;
    }
    let word = |b: Option<&u8>| b.is_some_and(u8::is_ascii_alphanumeric);
    let joint = |b: Option<&u8>| b.is_some_and(|c| b"-_.+~".contains(c));
    occurrences(data, needle).any(|i| {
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
    occurrences(data, needle).any(|i| {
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
        return Err("7z isn't installed, so Housekeeper can't look inside AppImages".into());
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

/// Name, version and update source. Cached on disk until the AppImage changes;
/// a failed read isn't cached, so it is tried again next time.
pub fn inspect(path: &Path) -> Info {
    inspect_in(&cache_dir(), path, read_info)
}

fn inspect_in(dir: &Path, path: &Path, read: impl FnOnce(&Path) -> Info) -> Info {
    let Some(print) = fingerprint(path) else { return read(path) };
    if let Some(info) = load(dir, &print).and_then(|c| c.info) {
        return info;
    }
    let info = read(path);
    if info.error.is_none() {
        update(dir, &print, |c| c.info = Some(info.clone()));
    }
    info
}

/// Look inside the AppImage with 7z (no cache).
fn read_info(path: &Path) -> Info {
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

    // 3. Fall back to a version in the file name, e.g. "Example-0.2.50-linux-x64.AppImage".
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
        assert_eq!(version_in_name("Example-0.2.50-linux-x64.AppImage").as_deref(), Some("0.2.50"));
        assert_eq!(version_in_name("example-0.18.0-x86_64.AppImage").as_deref(), Some("0.18.0"));
        assert_eq!(version_in_name("LongExampleName_v0.2.4_linux.AppImage").as_deref(), Some("0.2.4"));
        assert_eq!(version_in_name("T3-Code-x86_64.AppImage"), None);
    }

    #[test]
    fn matches_whole_versions_only() {
        assert!(contains_version(b"example v0.31.0 (commit abc)", b"0.31.0"));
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
    fn finds_overlapping_matches() {
        // A non-overlapping search would see only the first "vv" in "vvv", which fails the check.
        assert!(contains_build(b"vvv", b"vv"));
        assert_eq!(occurrences(b"aaaa", b"aa").collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(occurrences(b"abc", b"abcd").count(), 0);
        // A later copy still counts when the first one is part of a longer version.
        assert!(contains_version(b"10.31.0 and 0.31.0 ", b"0.31.0"));
        assert!(contains_build(b"x2026.1-abc 2026.1-abc", b"2026.1-abc"));
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("housekeeper-appimage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn caches_inspections_until_the_file_changes() {
        let dir = temp("inspect");
        let cache = dir.join("cache");
        let app = dir.join("App.AppImage");
        std::fs::write(&app, b"v1").unwrap();
        let found = || Info { name: Some("App".into()), version: Some("1.0".into()), github: Some("o/r".into()), ..Default::default() };
        // A failed read isn't cached.
        let failed = inspect_in(&cache, &app, |_| Info { error: Some("7z took longer than 60s".into()), ..Default::default() });
        assert!(failed.error.is_some());
        let first = inspect_in(&cache, &app, |_| found());
        assert_eq!(first.version.as_deref(), Some("1.0"));
        let again = inspect_in(&cache, &app, |_| panic!("read twice"));
        assert_eq!((again.name.as_deref(), again.github.as_deref(), again.error), (Some("App"), Some("o/r"), None));
        // A replaced file is read again, and overwrites its one cache file.
        std::fs::write(&app, b"version two").unwrap();
        let second = inspect_in(&cache, &app, |_| Info { version: Some("2.0".into()), ..Default::default() });
        assert_eq!(second.version.as_deref(), Some("2.0"));
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn caches_contains_answers() {
        let dir = temp("contains");
        let cache = dir.join("cache");
        let app = dir.join("App.AppImage");
        std::fs::write(&app, b"v1").unwrap();
        assert!(contains_in(&cache, &app, "x", "1.0", false, |_, _, _, _| Err("7z failed".into())).is_err());
        assert_eq!(contains_in(&cache, &app, "/usr/bin/x", "1.0", false, |_, inner, _, _| Ok((inner == "usr/bin/x", None))), Ok((true, None)));
        // Same question (the leading "/" doesn't matter): answered from the cache.
        assert_eq!(contains_in(&cache, &app, "usr/bin/x", "1.0", false, |_, _, _, _| panic!("scanned twice")), Ok((true, None)));
        // A different version or mode is a new question.
        assert_eq!(contains_in(&cache, &app, "usr/bin/x", "1.0", true, |_, _, _, _| Ok((false, Some("0.9".into())))), Ok((false, Some("0.9".into()))));
        assert_eq!(contains_in(&cache, &app, "usr/bin/x", "1.0", true, |_, _, _, _| panic!("scanned twice")), Ok((false, Some("0.9".into()))));
        // `contains` filling the file first doesn't make `inspect` return an empty answer.
        let info = inspect_in(&cache, &app, |_| Info { name: Some("App".into()), ..Default::default() });
        assert_eq!(info.name.as_deref(), Some("App"));
        // Both kinds of answer live side by side.
        assert_eq!(contains_in(&cache, &app, "usr/bin/x", "1.0", false, |_, _, _, _| panic!("scanned twice")), Ok((true, None)));
        assert_eq!(inspect_in(&cache, &app, |_| panic!("read twice")).name.as_deref(), Some("App"));
        // A changed file forgets every answer.
        std::fs::write(&app, b"version two").unwrap();
        assert_eq!(contains_in(&cache, &app, "usr/bin/x", "1.0", false, |_, _, _, _| Ok((false, Some("0.9".into())))), Ok((false, Some("0.9".into()))));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn finds_the_installed_build_shaped_like_the_latest() {
        let data = b"lib 0.103.17 x\0INFO Example 0.131.0+g4f9ec1e \0v=0.131.0+g4f9ec1e;0.131.0+g4f9ec1ebinary\0";
        assert_eq!(like(data, "0.132.0+g6db2b82").as_deref(), Some("0.131.0+g4f9ec1e"));
        // A bare version could be anything's, and a different shape doesn't count.
        assert_eq!(like(data, "0.132.0"), None);
        assert_eq!(like(b"1.2+g4f9ec1e", "0.132.0+g6db2b82"), None);
        assert_eq!(like(b"x0.131.0+g4f9ec1e", "0.132.0+g6db2b82").as_deref(), Some("0.131.0+g4f9ec1e"));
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
        let listing = "Path = example.desktop\nFolder = -\nMode = lrwxrwxrwx\n\nPath = example.png\nMode = -rw-r--r--\n";
        let e = entries(listing);
        assert_eq!(e.len(), 2);
        assert!(e[0].symlink && !e[1].symlink);
        assert_eq!(resolve("", "usr/share/applications/example.desktop").as_deref(), Some("usr/share/applications/example.desktop"));
        assert_eq!(resolve("usr/bin", "../lib/x").as_deref(), Some("usr/lib/x"));
        assert_eq!(resolve("", "/usr/x").as_deref(), Some("usr/x"));
        assert_eq!(resolve("", "../x"), None);
    }

    #[test]
    fn reads_desktop_entry_only() {
        let text = "[Desktop Entry]\nName=Example\nName[de]=X\nX-AppImage-Version=\n[Desktop Action new]\nName=New window\n";
        assert_eq!(desktop_fields(text), (Some("Example".into()), None));
        let text = "[Desktop Entry]\nName = Spaced\nX-AppImage-Version=1.2.3\n";
        assert_eq!(desktop_fields(text), (Some("Spaced".into()), Some("1.2.3".into())));
    }
}
