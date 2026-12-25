//! Which sidebar category an app belongs to: a built-in list for well-known apps, then the
//! categories its menu entry names, then where it came from.

use crate::model::Row;

/// The categories, in the order the window lists them.
pub const ALL: [&str; 7] = ["Games", "Internet", "Development", "Media", "Documents", "Utilities", "System"];

/// Apps whose menu entry is missing, or says something less useful.
const KNOWN: [(&str, &[&str]); 7] = [
    ("Games", &["epic games launcher", "demo-service", "heroic", "prism launcher", "proton-ge", "protonplus", "protontricks", "sober", "demogame", "steam", "lutris", "bottles"]),
    ("Internet", &["demoapp", "chat nightly", "discord", "firefox", "localsend", "demo vpn", "demostore", "demochat"]),
    ("Development", &["android platform tools", "chatgpt", "claude code", "claude desktop", "codex", "homebrew packages", "kontainer", "opencode", "rust", "warp", "zed", "t3 code (beta)"]),
    ("Media", &["easy effects", "gwenview", "obs studio", "demomusic", "demolauncher", "vlc", "gimp"]),
    ("Documents", &["okular", "zettlr", "obsidian"]),
    ("Utilities", &["bitwarden password manager", "corex hardware monitor", "filelight", "flatseal", "furmark", "gear lever", "kcalc", "openrgb", "demopalette", "warehouse"]),
    ("System", &["bazzite system image", "uefi dbx", "firmware", "flatpak runtimes", "flatpak runtimes (system)", "flatpak runtimes (user)"]),
];

/// The position of a category in `ALL`.
pub fn index(name: &str) -> Option<usize> {
    ALL.iter().position(|c| c.eq_ignore_ascii_case(name))
}

/// Work out `category` for rows that have none. Reads menu entries, so not for the window's thread.
pub fn fill(rows: &mut [Row]) {
    for r in rows.iter_mut().filter(|r| r.category.is_none()) {
        r.category = Some(pick(&r.name, &r.kind, crate::icons::desktop_categories(&r.name).as_deref()).to_string());
    }
}

fn pick(name: &str, kind: &str, menu: Option<&str>) -> &'static str {
    let name = name.trim().to_lowercase();
    if let Some((c, _)) = KNOWN.iter().find(|(_, apps)| apps.contains(&name.as_str())) {
        return c;
    }
    // More telling words first: a video editor is often "AudioVideo;Utility".
    let words: Vec<&str> = menu.unwrap_or("").split(';').map(str::trim).collect();
    let menu_words = [
        ("Game", "Games"),
        ("Development", "Development"),
        ("Office", "Documents"),
        ("AudioVideo", "Media"),
        ("Audio", "Media"),
        ("Video", "Media"),
        ("Graphics", "Media"),
        ("Network", "Internet"),
    ];
    if let Some((_, c)) = menu_words.iter().find(|(w, _)| words.contains(w)) {
        return c;
    }
    match kind.split([' ', ',']).next().unwrap_or("") {
        "system" | "firmware" | "housekeeper" => "System",
        "brew" | "distrobox" | "container" | "rustup" | "npm" => "Development",
        "proton" => "Games",
        _ => "Utilities",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_category() {
        assert_eq!(pick("Firefox", "flatpak system", None), "Internet");
        // The built-in list wins over the menu entry.
        assert_eq!(pick("ProtonPlus", "flatpak system", Some("Utility;")), "Games");
        assert_eq!(pick("Kdenlive", "flatpak user", Some("Qt;KDE;AudioVideo;Utility;")), "Media");
        assert_eq!(pick("Some Game", "app", Some("Game;Network;")), "Games");
        assert_eq!(pick("LibreOffice", "app", Some("Office;")), "Documents");
        assert_eq!(pick("fedora-box (container)", "distrobox", None), "Development");
        assert_eq!(pick("Laptop BIOS", "firmware", None), "System");
        assert_eq!(pick("mystery", "appimage", None), "Utilities");
    }

    #[test]
    fn known_apps_are_listed_once_under_real_categories() {
        let mut seen = std::collections::HashSet::new();
        for (c, apps) in KNOWN {
            assert!(index(c).is_some(), "{c}");
            for a in apps {
                assert_eq!(*a, a.to_lowercase());
                assert!(seen.insert(*a), "{a} is listed twice");
            }
        }
    }
}
