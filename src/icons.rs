//! Find an icon file for each row: inside an AppImage, in Flatpak's exports, from a package's
//! .desktop file, or from the desktop's icon theme. Everything here is a few file reads;
//! only an AppImage seen for the first time runs `7z`, and its icon is then cached.

use crate::config::{App, cache_dir};
use crate::util::{expand, fnv1a, home, run};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, RwLock};

/// `/etc/os-release`, read once per run.
pub fn os_release() -> &'static str {
    static OS: OnceLock<String> = OnceLock::new();
    OS.get_or_init(|| std::fs::read_to_string("/etc/os-release").unwrap_or_default())
}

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
        // Each index.theme is read once, though both passes below look at it.
        let mut texts: HashMap<PathBuf, Option<String>> = HashMap::new();
        let mut read = |p: PathBuf| texts.entry(p).or_insert_with_key(|p| std::fs::read_to_string(p).ok()).clone();
        let mut order: Vec<String> = vec![];
        let mut queue: Vec<String> = current_theme().into_iter().collect();
        while let Some(t) = queue.first().cloned() {
            queue.remove(0);
            if order.contains(&t) || order.len() > 8 {
                continue;
            }
            order.push(t.clone());
            if let Some(index) = bases.iter().find_map(|b| read(b.join(&t).join("index.theme"))) {
                if let Some(inherits) = ini_sections(&index).get("Icon Theme").and_then(|g| g.get("Inherits")) {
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
                let Some(index) = read(root.join("index.theme")) else {
                    // Flatpak's exported hicolor has an index; a base without one adds nothing.
                    continue;
                };
                let groups = ini_sections(&index);
                let empty = HashMap::new();
                let head = groups.get("Icon Theme").unwrap_or(&empty);
                let list = head.get("Directories").copied().unwrap_or_default();
                let scaled = head.get("ScaledDirectories").copied().unwrap_or_default();
                for sub in list.split(',').chain(scaled.split(',')).map(str::trim).filter(|s| !s.is_empty()) {
                    let group = groups.get(sub).unwrap_or(&empty);
                    let value = |key: &str| group.get(key).copied();
                    // Only folders with app-like icons; skips actions, emblems, status and the like.
                    let context = value("Context").unwrap_or_default();
                    if !["Applications", "Places", "Devices", "MimeTypes", "Categories", ""].contains(&context) {
                        continue;
                    }
                    let scale: u32 = value("Scale").and_then(|s| s.parse().ok()).unwrap_or(1);
                    if scale != 1 || sub.contains("symbolic") {
                        continue;
                    }
                    let size: u32 = value("Size").and_then(|s| s.parse().ok()).unwrap_or(0);
                    let scalable = value("Type") == Some("Scalable") || sub.starts_with("scalable");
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

/// Every group of an ini-style file (index.theme) in one pass: group -> key -> value.
/// Like `ini_value`, the first value of a key wins, even across repeated groups.
fn ini_sections(text: &str) -> HashMap<&str, HashMap<&str, &str>> {
    let mut groups: HashMap<&str, HashMap<&str, &str>> = HashMap::new();
    let mut current: Option<&str> = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            // `ini_value` matches the whole line "[group]", so anything else names no group.
            current = line.strip_prefix('[').and_then(|l| l.strip_suffix(']'));
        } else if let (Some(group), Some((k, v))) = (current, line.split_once('=')) {
            groups.entry(group).or_default().entry(k.trim()).or_insert(v.trim());
        }
    }
    groups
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
/// Cached for the run, so repeated checks don't stat every size again.
pub fn flatpak(id: &str, user: bool) -> Option<PathBuf> {
    static SEEN: OnceLock<RwLock<HashMap<(String, bool), Option<PathBuf>>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    let key = (id.to_string(), user);
    if let Some(hit) = seen.read().ok().and_then(|s| s.get(&key).cloned()) {
        // A found icon is checked again (one stat): the app may have been removed since.
        if hit.as_deref().is_none_or(Path::is_file) {
            return hit;
        }
    }
    let found = flatpak_find(id, user);
    if let Ok(mut s) = seen.write() {
        s.insert(key, found.clone());
    }
    found
}

fn flatpak_find(id: &str, user: bool) -> Option<PathBuf> {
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

/// The icon named by an installed RPM's .desktop file. Cached for the run, so `rpm -ql`
/// runs once per package.
pub fn rpm(package: &str) -> Option<PathBuf> {
    static SEEN: OnceLock<RwLock<HashMap<String, Option<PathBuf>>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    if let Some(hit) = seen.read().ok().and_then(|s| s.get(package).cloned()) {
        if hit.as_deref().is_none_or(Path::is_file) {
            return hit;
        }
    }
    let found = rpm_find(package);
    if let Ok(mut s) = seen.write() {
        s.insert(package.to_string(), found.clone());
    }
    found
}

fn rpm_find(package: &str) -> Option<PathBuf> {
    let files = run(10, "rpm", &["-ql", package]).ok()?;
    files
        .lines()
        .filter(|f| f.ends_with(".desktop") && f.contains("/applications/"))
        .find_map(|f| std::fs::read_to_string(f).ok().and_then(|t| desktop_value(&t, "Icon")))
        .and_then(|icon| lookup(&icon))
}

/// Installed .desktop files' icons, by lowercase Name and by lowercase file stem, read once per run.
/// The first file wins, so the user's own entries come before system ones.
struct DesktopIndex {
    by_name: HashMap<String, String>,
    by_stem: HashMap<String, String>,
    /// `Categories=` by lowercase Name.
    categories: HashMap<String, String>,
}

fn desktop_index() -> &'static DesktopIndex {
    static INDEX: OnceLock<DesktopIndex> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut dirs = vec![data_home().join("applications")];
        let data = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        dirs.extend(data.split(':').filter(|d| d.starts_with('/')).map(|d| Path::new(d).join("applications")));
        let mut out = DesktopIndex { by_name: HashMap::new(), by_stem: HashMap::new(), categories: HashMap::new() };
        for dir in dirs {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|e| e != "desktop") {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&path) else { continue };
                if let (Some(name), Some(c)) = (desktop_value(&text, "Name"), desktop_value(&text, "Categories")) {
                    out.categories.entry(name.to_lowercase()).or_insert(c);
                }
                if let (Some(name), Some(icon)) = (desktop_value(&text, "Name"), desktop_value(&text, "Icon")) {
                    let stem = path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
                    out.by_name.entry(name.to_lowercase()).or_insert_with(|| icon.clone());
                    out.by_stem.entry(stem).or_insert(icon);
                }
            }
        }
        out
    })
}

/// The `Categories=` line of the menu entry with this name.
pub fn desktop_categories(name: &str) -> Option<String> {
    desktop_index().categories.get(&name.trim().to_lowercase()).cloned()
}

/// The icon of an installed app whose menu entry has this name (or file name).
pub fn by_name(name: &str) -> Option<PathBuf> {
    let want = name.trim().to_lowercase();
    if want.is_empty() {
        return None;
    }
    let index = desktop_index();
    index.by_name.get(&want).or_else(|| index.by_stem.get(&want)).and_then(|icon| lookup(icon))
}

/// An icon for a configured `[[app]]`, trying each place it may be installed.
pub fn for_app(app: &App) -> Option<PathBuf> {
    app.icon
        .as_deref()
        .and_then(|i| if i.starts_with('~') { lookup(&expand(i).to_string_lossy()) } else { lookup(i) })
        .or_else(|| app.installed_flatpak.as_deref().and_then(|id| flatpak(id, true)))
        .or_else(|| app.installed_appimage.as_deref().map(expand).filter(|p| p.is_file()).and_then(|p| appimage(&p)))
        .or_else(|| app.installed_rpm.as_deref().and_then(rpm))
        .or_else(|| by_name(&app.name))
        .or_else(|| lookup(&icon_name(&app.name)))
}

/// The usual icon name for an app whose menu entry is called something else:
/// Claude Desktop's entry is "Claude", its icon "claude-desktop".
fn icon_name(app: &str) -> String {
    app.split_whitespace().collect::<Vec<_>>().join("-").to_lowercase()
}

/// A stand-in for rows that aren't one app: the system image, Homebrew, containers, runtimes.
pub fn generic(kind: &str) -> Option<PathBuf> {
    let names: Vec<String> = if kind == "system" {
        let logo = os_release().lines().find_map(|l| l.strip_prefix("LOGO=")).map(|l| l.trim_matches('"').to_string());
        logo.into_iter().chain(["distributor-logo".to_string(), "system-software-update".to_string()]).collect()
    } else if kind.starts_with("distrobox") {
        vec!["terminal-distrobox-icon".into(), "utilities-terminal".into()]
    } else if kind.starts_with("brew") || kind.starts_with("flatpak") {
        vec!["package-x-generic".into()]
    } else if kind == "firmware" {
        vec!["org.freedesktop.fwupd".into(), "org.gnome.Firmware".into()]
    } else {
        vec![]
    };
    names.iter().find_map(|n| lookup(n))
}

// ── AppImages ─────────────────────────────────────────────────────────────────

/// Cache key for one AppImage file: its path, size and modified time.
fn cache_key(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let key = format!("{}\0{}\0{modified}", path.display(), meta.len());
    Some(format!("{:016x}", fnv1a(key.as_bytes())))
}

/// The AppImage's own icon, read out of it without running it and cached under the Housekeeper cache.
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
        let dir = std::env::temp_dir().join(format!("housekeeper-icons-{name}-{}", std::process::id()));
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
        let groups = ini_sections(index);
        assert_eq!(groups["Icon Theme"]["Inherits"], "breeze,hicolor");
        assert_eq!(groups["apps/48"]["Size"], "48");
        assert_eq!(groups["apps/48"].get("Inherits"), None);
        // First value wins, as with `ini_value`, even in a repeated group.
        let twice = "[a]\nk = 1\nk=2\n[b]\nk=3\n[a]\nk=4\nj=5\nnot a pair\n";
        let groups = ini_sections(twice);
        assert_eq!((groups["a"]["k"], groups["a"]["j"], groups["b"]["k"]), ("1", "5", "3"));
        assert_eq!(ini_value(twice, "a", "k").as_deref(), Some("1"));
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
    fn uses_the_configured_icon_first() {
        assert_eq!(icon_name("Claude  Desktop"), "claude-desktop");
        let dir = temp("configured");
        let png = dir.join("x.png");
        std::fs::write(&png, b"\x89PNG").unwrap();
        let mut app = App { name: "No Such App 7f3a".into(), icon: Some(png.to_string_lossy().into_owned()), ..Default::default() };
        assert_eq!(for_app(&app), Some(png));
        // A missing file falls through to the usual places, here to none.
        app.icon = Some(dir.join("gone.png").to_string_lossy().into_owned());
        assert_eq!(for_app(&app), None);
        std::fs::remove_dir_all(&dir).unwrap();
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
