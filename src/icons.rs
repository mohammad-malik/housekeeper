//! Find an icon file for each row: inside an AppImage, in Flatpak's exports, from a package's
//! .desktop file, or from the desktop's icon theme. Everything here is a few file reads;
//! only an AppImage seen for the first time runs `7z`, and its icon is then cached.

use crate::config::{App, cache_dir};
use crate::util::{expand, home, run};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// The value of `key` in the `[Desktop Entry]` group of a .desktop file.
pub fn desktop_value(text: &str, key: &str) -> Option<String> {
    let mut in_entry = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == key && !v.trim().is_empty() {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

// ── Icon themes ───────────────────────────────────────────────────────────────

/// One folder of an icon theme, e.g. `/usr/share/icons/breeze/apps/48`.
struct Dir {
    path: PathBuf,
    /// 0 for scalable.
    size: u32,
    scalable: bool,
}

/// Folders that hold icon themes, most specific first.
fn icon_bases() -> Vec<PathBuf> {
    let mut bases = vec![data_home().join("icons"), home().join(".icons")];
    let dirs = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    bases.extend(dirs.split(':').filter(|d| d.starts_with('/')).map(|d| Path::new(d).join("icons")));
    for extra in [flatpak_exports(true), flatpak_exports(false)] {
        let p = extra.join("icons");
        if !bases.contains(&p) {
            bases.push(p);
        }
    }
    bases
}

fn data_home() -> PathBuf {
    crate::util::xdg_dir("XDG_DATA_HOME", "~/.local/share")
}

/// `share` under a Flatpak installation's exports.
fn flatpak_exports(user: bool) -> PathBuf {
    if user { data_home().join("flatpak/exports/share") } else { PathBuf::from("/var/lib/flatpak/exports/share") }
}

/// The desktop's icon theme: KDE's setting, then GNOME's, else none (hicolor only).
fn current_theme() -> Option<String> {
    // KDE reads kdeglobals from the user's config, then each XDG_CONFIG_DIRS folder
    // (Plasma keeps the look-and-feel default in ~/.config/kdedefaults).
    let mut configs = vec![crate::util::xdg_dir("XDG_CONFIG_HOME", "~/.config")];
    let dirs = std::env::var("XDG_CONFIG_DIRS").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| "/etc/xdg".into());
    configs.extend(dirs.split(':').filter(|d| d.starts_with('/')).map(PathBuf::from));
    for dir in configs {
        if let Some(theme) = std::fs::read_to_string(dir.join("kdeglobals")).ok().and_then(|t| ini_value(&t, "Icons", "Theme")) {
            return Some(theme).filter(|t| !t.is_empty());
        }
    }
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_uppercase();
    if desktop.contains("KDE") {
        return Some("breeze".into());
    }
    // GNOME and friends. Only asked when KDE has no setting, since starting gsettings costs a little.
    if desktop.contains("GNOME") {
        if let Ok(v) = run(5, "gsettings", &["get", "org.gnome.desktop.interface", "icon-theme"]) {
            return Some(v.trim().trim_matches('\'').to_string()).filter(|v| !v.is_empty());
        }
    }
    None
}

/// Every folder of the current theme, the themes it inherits, then hicolor; best size first within each theme.
fn theme_dirs() -> &'static [Dir] {
    static DIRS: OnceLock<Vec<Dir>> = OnceLock::new();
    DIRS.get_or_init(|| {
        let bases = icon_bases();
        let mut order: Vec<String> = vec![];
        let mut queue: Vec<String> = current_theme().into_iter().collect();
        while let Some(t) = queue.first().cloned() {
            queue.remove(0);
            if order.contains(&t) || order.len() > 8 {
                continue;
            }
            order.push(t.clone());
            if let Some(index) = bases.iter().find_map(|b| std::fs::read_to_string(b.join(&t).join("index.theme")).ok()) {
                if let Some(inherits) = ini_value(&index, "Icon Theme", "Inherits") {
                    queue.extend(inherits.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && s != "hicolor"));
                }
            }
        }
        order.push("hicolor".into());
        let mut out = vec![];
        for theme in order {
            let mut dirs: Vec<Dir> = vec![];
            for base in &bases {
                let root = base.join(&theme);
                let Ok(index) = std::fs::read_to_string(root.join("index.theme")) else {
                    // Flatpak's exported hicolor has an index; a base without one adds nothing.
                    continue;
                };
                let list = ini_value(&index, "Icon Theme", "Directories").unwrap_or_default();
                let scaled = ini_value(&index, "Icon Theme", "ScaledDirectories").unwrap_or_default();
                for sub in list.split(',').chain(scaled.split(',')).map(str::trim).filter(|s| !s.is_empty()) {
                    // Only folders with app-like icons; skips actions, emblems, status and the like.
                    let context = ini_value(&index, sub, "Context").unwrap_or_default();
                    if !["Applications", "Places", "Devices", "MimeTypes", "Categories", ""].contains(&context.as_str()) {
                        continue;
                    }
                    let scale: u32 = ini_value(&index, sub, "Scale").and_then(|s| s.parse().ok()).unwrap_or(1);
                    if scale != 1 || sub.contains("symbolic") {
                        continue;
                    }
                    let size: u32 = ini_value(&index, sub, "Size").and_then(|s| s.parse().ok()).unwrap_or(0);
                    let scalable = ini_value(&index, sub, "Type").as_deref() == Some("Scalable") || sub.starts_with("scalable");
                    let path = root.join(sub);
                    if path.is_dir() {
                        dirs.push(Dir { path, size, scalable });
                    }
                }
            }
            dirs.sort_by_key(|d| rank(d.size, d.scalable));
            out.extend(dirs);
        }
        out
    })
}

/// Lower is better: about 64 px, then scalable, then larger, then smaller.
fn rank(size: u32, scalable: bool) -> u32 {
    match (size, scalable) {
        (64, _) => 0,
        (_, true) => 1,
        (s, _) if s > 64 => 2 + (s - 64) / 16,
        (s, _) => 100 + (64 - s),
    }
}

/// A key from one group of an ini-style file (index.theme).
fn ini_value(text: &str, group: &str, key: &str) -> Option<String> {
    let header = format!("[{group}]");
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == header;
        } else if inside {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim() == key {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    None
}

/// Resolve an icon name (or a full path) the way a desktop would, cached for the run.
pub fn lookup(name: &str) -> Option<PathBuf> {
    static SEEN: OnceLock<Mutex<HashMap<String, Option<PathBuf>>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    if let Some(hit) = seen.lock().ok().and_then(|s| s.get(name).cloned()) {
        return hit;
    }
    let found = find(name);
    if let Ok(mut s) = seen.lock() {
        s.insert(name.to_string(), found.clone());
    }
    found
}

fn find(name: &str) -> Option<PathBuf> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    if name.starts_with('/') {
        let p = PathBuf::from(name);
        return (p.is_file() && usable(&p)).then_some(p);
    }
    // Some .desktop files name the file ("app.png") rather than the icon.
    let stem = name.strip_suffix(".png").or_else(|| name.strip_suffix(".svg")).unwrap_or(name);
    for d in theme_dirs() {
        for ext in ["png", "svg"] {
            let p = d.path.join(format!("{stem}.{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    for ext in ["png", "svg"] {
        let p = Path::new("/usr/share/pixmaps").join(format!("{stem}.{ext}"));
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// The window can draw PNG and SVG files.
fn usable(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png") || e.eq_ignore_ascii_case("svg"))
}

// ── Per kind of app ───────────────────────────────────────────────────────────

/// A Flatpak app's exported icon, from the installation it lives in (`user`), else the other one.
pub fn flatpak(id: &str, user: bool) -> Option<PathBuf> {
    for share in [flatpak_exports(user), flatpak_exports(!user)] {
        let hicolor = share.join("icons/hicolor");
        for size in ["64x64", "scalable", "128x128", "96x96", "48x48", "256x256", "512x512"] {
            for ext in ["png", "svg"] {
                let p = hicolor.join(size).join("apps").join(format!("{id}.{ext}"));
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// The icon named by an installed RPM's .desktop file.
pub fn rpm(package: &str) -> Option<PathBuf> {
    let files = run(10, "rpm", &["-ql", package]).ok()?;
    files
        .lines()
        .filter(|f| f.ends_with(".desktop") && f.contains("/applications/"))
        .find_map(|f| std::fs::read_to_string(f).ok().and_then(|t| desktop_value(&t, "Icon")))
        .and_then(|icon| lookup(&icon))
}

/// Installed .desktop files as (Name, Icon, file stem), read once per run.
fn desktop_index() -> &'static [(String, String, String)] {
    static INDEX: OnceLock<Vec<(String, String, String)>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut dirs = vec![data_home().join("applications")];
        let data = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        dirs.extend(data.split(':').filter(|d| d.starts_with('/')).map(|d| Path::new(d).join("applications")));
        let mut out = vec![];
        for dir in dirs {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|e| e != "desktop") {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&path) else { continue };
                if let (Some(name), Some(icon)) = (desktop_value(&text, "Name"), desktop_value(&text, "Icon")) {
                    let stem = path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
                    out.push((name.to_lowercase(), icon, stem));
                }
            }
        }
        out
    })
}

/// The icon of an installed app whose menu entry has this name (or file name).
pub fn by_name(name: &str) -> Option<PathBuf> {
    let want = name.trim().to_lowercase();
    if want.is_empty() {
        return None;
    }
    let index = desktop_index();
    index
        .iter()
        .find(|(n, _, _)| *n == want)
        .or_else(|| index.iter().find(|(_, _, stem)| *stem == want))
        .and_then(|(_, icon, _)| lookup(icon))
}

/// An icon for a configured `[[app]]`, trying each place it may be installed.
pub fn for_app(app: &App) -> Option<PathBuf> {
    app.installed_flatpak
        .as_deref()
        .and_then(|id| flatpak(id, true))
        .or_else(|| app.installed_appimage.as_deref().map(expand).filter(|p| p.is_file()).and_then(|p| appimage(&p)))
        .or_else(|| app.installed_rpm.as_deref().and_then(rpm))
        .or_else(|| by_name(&app.name))
}

/// A stand-in for rows that aren't one app: the system image, Homebrew, containers, runtimes.
pub fn generic(kind: &str) -> Option<PathBuf> {
    let names: Vec<String> = if kind == "system" {
        let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let logo = os.lines().find_map(|l| l.strip_prefix("LOGO=")).map(|l| l.trim_matches('"').to_string());
        logo.into_iter().chain(["distributor-logo".to_string(), "system-software-update".to_string()]).collect()
    } else if kind.starts_with("distrobox") {
        vec!["terminal-distrobox-icon".into(), "utilities-terminal".into()]
    } else if kind.starts_with("brew") || kind.starts_with("flatpak") {
        vec!["package-x-generic".into()]
    } else {
        vec![]
    };
    names.iter().find_map(|n| lookup(n))
}

// ── AppImages ─────────────────────────────────────────────────────────────────

/// A stable 64-bit FNV-1a hash, so cache names stay the same between runs and Rust versions.
fn fnv(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf29ce484222325, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
}

/// Cache key for one AppImage file: its path, size and modified time.
fn cache_key(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let key = format!("{}\0{}\0{modified}", path.display(), meta.len());
    Some(format!("{:016x}", fnv(key.as_bytes())))
}

/// The AppImage's own icon, read out of it without running it and cached under the upcheck cache.
/// A file with no icon is remembered too, so it isn't searched again until it changes.
pub fn appimage(path: &Path) -> Option<PathBuf> {
    appimage_in(&cache_dir().join("icons"), path, crate::appimage::icon)
}

fn appimage_in(dir: &Path, path: &Path, extract: impl FnOnce(&Path) -> Result<Option<Vec<u8>>, String>) -> Option<PathBuf> {
    let key = cache_key(path)?;
    for ext in ["png", "svg"] {
        let p = dir.join(format!("{key}.{ext}"));
        if p.is_file() {
            return Some(p);
        }
    }
    let none = dir.join(format!("{key}.none"));
    if none.exists() {
        return None;
    }
    std::fs::create_dir_all(dir).ok()?;
    // Couldn't read the AppImage this time (7z missing or slow): try again next check.
    let found = extract(path).ok()?;
    let saved = found.and_then(|data| {
        let (bytes, ext) = prepare(data)?;
        let dest = dir.join(format!("{key}.{ext}"));
        // Written aside and renamed: two checks at once never see half a file.
        let tmp = dir.join(format!(".{key}.{}.tmp", std::process::id()));
        std::fs::write(&tmp, bytes).ok()?;
        std::fs::rename(&tmp, &dest).map_err(|_| std::fs::remove_file(&tmp)).ok()?;
        Some(dest)
    });
    if saved.is_none() {
        let _ = std::fs::write(&none, b"");
    }
    saved
}

/// PNGs are shrunk to 128 px (some apps ship 1024 px ones); SVGs are kept as they are.
fn prepare(data: Vec<u8>) -> Option<(Vec<u8>, &'static str)> {
    if data.starts_with(b"\x89PNG") {
        let img = image::load_from_memory_with_format(&data, image::ImageFormat::Png).ok()?;
        if img.width() <= 128 && img.height() <= 128 {
            return Some((data, "png"));
        }
        let small = img.resize(128, 128, image::imageops::FilterType::Lanczos3);
        let mut out = std::io::Cursor::new(vec![]);
        small.write_to(&mut out, image::ImageFormat::Png).ok()?;
        return Some((out.into_inner(), "png"));
    }
    let head = String::from_utf8_lossy(&data[..data.len().min(1024)]).to_lowercase();
    if head.contains("<svg") || (head.trim_start().starts_with("<?xml") && String::from_utf8_lossy(&data).contains("<svg")) {
        return Some((data, "svg"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("upcheck-icons-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reads_desktop_and_theme_files() {
        let text = "[Desktop Entry]\nName=DemoApp\nIcon=demoapp\n[Desktop Action new]\nIcon=other\n";
        assert_eq!(desktop_value(text, "Icon").as_deref(), Some("demoapp"));
        assert_eq!(desktop_value("[Desktop Action x]\nIcon=a\n", "Icon"), None);
        let index = "[Icon Theme]\nInherits=breeze,hicolor\nDirectories=apps/48\n\n[apps/48]\nSize=48\nContext=Applications\n";
        assert_eq!(ini_value(index, "Icon Theme", "Inherits").as_deref(), Some("breeze,hicolor"));
        assert_eq!(ini_value(index, "apps/48", "Size").as_deref(), Some("48"));
        assert_eq!(ini_value(index, "apps/48", "Inherits"), None);
    }

    #[test]
    fn prefers_64_px_then_scalable() {
        let mut sizes = [(16, false), (512, false), (0, true), (48, false), (64, false), (128, false)];
        sizes.sort_by_key(|(s, sc)| rank(*s, *sc));
        assert_eq!(sizes, [(64, false), (0, true), (128, false), (512, false), (48, false), (16, false)]);
    }

    #[test]
    fn caches_appimage_icons_by_file() {
        let dir = temp("cache");
        let app = dir.join("App.AppImage");
        std::fs::write(&app, b"v1").unwrap();
        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec();
        let first = appimage_in(&dir.join("icons"), &app, |_| Ok(Some(svg.clone()))).unwrap();
        assert_eq!(first.extension().unwrap(), "svg");
        // Cached: no second extraction while the file is unchanged.
        let again = appimage_in(&dir.join("icons"), &app, |_| panic!("extracted twice"));
        assert_eq!(again.as_deref(), Some(first.as_path()));
        // A replaced file gets a fresh look; one with no icon is remembered as such.
        std::fs::write(&app, b"version two").unwrap();
        assert_eq!(appimage_in(&dir.join("icons"), &app, |_| Err("7z took longer than 60s".into())), None);
        assert_eq!(std::fs::read_dir(dir.join("icons")).unwrap().count(), 1, "a failed read isn't remembered");
        assert_eq!(appimage_in(&dir.join("icons"), &app, |_| Ok(None)), None);
        assert_eq!(appimage_in(&dir.join("icons"), &app, |_| panic!("searched twice")), None);
        // Not an image at all.
        std::fs::write(&app, b"version three!").unwrap();
        assert_eq!(appimage_in(&dir.join("icons"), &app, |_| Ok(Some(b"MZ".to_vec()))), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shrinks_big_pngs() {
        let img = image::DynamicImage::new_rgba8(512, 256);
        let mut buf = std::io::Cursor::new(vec![]);
        img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        let (out, ext) = prepare(buf.into_inner()).unwrap();
        assert_eq!(ext, "png");
        let small = image::load_from_memory(&out).unwrap();
        assert_eq!((small.width(), small.height()), (128, 64));
    }

    #[test]
    fn resolves_full_paths() {
        let dir = temp("paths");
        let png = dir.join("x.png");
        std::fs::write(&png, b"\x89PNG").unwrap();
        assert_eq!(find(png.to_str().unwrap()).as_deref(), Some(png.as_path()));
        assert_eq!(find(dir.join("x.xpm").to_str().unwrap()), None);
        assert_eq!(find(""), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
