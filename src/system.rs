//! Checks that need no setup: Flatpak, the rpm-ostree system image, Homebrew,
//! Distrobox containers and AppImages in the scanned folders.

use crate::appimage;
use crate::model::{Row, Status};
use crate::upstream;
use crate::util::{have, run, run_raw};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Every installed Flatpak app. Apps installed from a .flatpak file have a disabled
/// remote with no URL, so Flatpak can't update them; those are reported unless the
/// config tracks them (`claimed`).
pub fn flatpak(claimed: &HashSet<String>, ignore: &HashSet<String>) -> Vec<Row> {
    if !have("flatpak") {
        return vec![];
    }
    let mut rows = vec![];
    for scope in ["--user", "--system"] {
        let list = match run(30, "flatpak", &["list", "--app", scope, "--columns=application,name,version,origin"]) {
            Ok(s) => s,
            Err(e) => {
                rows.push(Row::error(format!("Flatpak {}", &scope[2..]), "flatpak", e));
                continue;
            }
        };
        if list.trim().is_empty() {
            continue;
        }
        // Remotes Flatpak can't pull from (sideloaded bundles).
        let remotes = run(30, "flatpak", &["remotes", scope, "--show-disabled", "--columns=name,url,options"]).unwrap_or_default();
        let dead: HashSet<&str> = remotes
            .lines()
            .map(|l| l.split('\t').collect::<Vec<_>>())
            .filter(|c| c.len() >= 2 && (c[1].trim().is_empty() || c.get(2).is_some_and(|o| o.contains("disabled"))))
            .map(|c| c[0])
            .collect();
        let updates = match run(90, "flatpak", &["remote-ls", "--updates", "--app", scope, "--columns=application,version"]) {
            Ok(s) => s,
            Err(e) => {
                rows.push(Row::error(format!("Flatpak {}", &scope[2..]), "flatpak", e));
                continue;
            }
        };
        let latest: HashMap<&str, &str> = updates
            .lines()
            .filter_map(|l| {
                let mut c = l.split('\t');
                Some((c.next()?.trim(), c.next().unwrap_or("").trim()))
            })
            .collect();
        let kind = format!("flatpak {}", &scope[2..]);
        for line in list.lines() {
            let c: Vec<&str> = line.split('\t').map(str::trim).collect();
            let [id, name, version, origin] = c[..] else { continue };
            if claimed.contains(id) || ignore.contains(&id.to_lowercase()) || ignore.contains(&name.to_lowercase()) {
                continue;
            }
            let mut row = Row::new(name, kind.clone());
            row.installed = Some(version.to_string()).filter(|v| !v.is_empty());
            if dead.contains(origin) {
                row.status = Status::NoSource;
                row.note = Some(format!(
                    "{id} was installed from a .flatpak file, so nothing updates it. Add it to sources.toml."
                ));
            } else if let Some(new) = latest.get(id) {
                row.status = Status::Update;
                row.latest = Some(if new.is_empty() { "newer build".into() } else { new.to_string() });
                row.fix = Some(format!("flatpak update {scope} -y {id}"));
            } else {
                row.status = Status::UpToDate;
                row.latest = row.installed.clone();
            }
            rows.push(row);
        }
    }
    rows
}

/// The booted rpm-ostree / bootc system image (Bazzite, Silverblue, Kinoite...).
pub fn rpm_ostree() -> Vec<Row> {
    if !have("rpm-ostree") || !Path::new("/run/ostree-booted").exists() {
        return vec![];
    }
    let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let os_name = os
        .lines()
        .find_map(|l| l.strip_prefix("NAME="))
        .map(|n| n.trim_matches('"').to_string())
        .unwrap_or_else(|| "System".into());
    let name = format!("{os_name} system image");
    let deployment = run(30, "rpm-ostree", &["status", "--json"])
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v["deployments"].as_array()?.iter().find(|d| d["booted"] == true).cloned())
        .unwrap_or_default();
    let booted = deployment["version"].as_str().map(str::to_string);
    let fix = if have("ujust") { "ujust update" } else { "rpm-ostree upgrade" };

    // Image-based systems (Bazzite, Bluefin...): `rpm-ostree upgrade --check` misses new
    // images, so ask the registry directly and compare digests.
    if let (Some(reference), Some(digest)) = (
        deployment["container-image-reference"].as_str(),
        deployment["container-image-reference-digest"].as_str(),
    ) {
        if let (Some(image), true) = (reference.split_once("docker://").map(|(_, r)| r), have("skopeo")) {
            return vec![image_check(name, image, digest, booted, fix)];
        }
    }

    let out = match run_raw(180, "rpm-ostree", &["upgrade", "--check"]) {
        Ok(o) => o,
        Err(e) => return vec![Row::error(name, "system", e)],
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut row = Row::new(name, "system");
    row.installed = booted.clone();
    // rpm-ostree exits 77 when there is nothing new.
    if out.status.code() == Some(77) || text.contains("No updates available") {
        row.status = Status::UpToDate;
        row.latest = booted;
    } else if out.status.success() {
        row.status = Status::Update;
        row.latest = text
            .lines()
            .find_map(|l| l.trim().strip_prefix("Version:"))
            .map(|v| v.trim().split(' ').next().unwrap_or("").to_string())
            .or(Some("newer image".into()));
        row.fix = Some(fix.into());
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        return vec![Row::error(row.name, "system", err.trim().lines().last().unwrap_or("check failed").to_string())];
    }
    vec![row]
}

fn image_check(name: String, image: &str, digest: &str, booted: Option<String>, fix: &str) -> Row {
    let url = format!("docker://{image}");
    let json = match run(90, "skopeo", &["inspect", "--no-tags", &url]) {
        Ok(s) => s,
        Err(e) => return Row::error(name, "system", e),
    };
    let v: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
    let remote_digest = v["Digest"].as_str().unwrap_or_default();
    let remote_version = v["Labels"]["org.opencontainers.image.version"].as_str().map(str::to_string);
    let mut row = Row::new(name, "system");
    row.installed = booted;
    row.latest = remote_version.or_else(|| Some("newer image".into()));
    if remote_digest.is_empty() || remote_digest == digest {
        row.status = Status::UpToDate;
        row.latest = row.installed.clone();
    } else {
        row.status = Status::Update;
        row.fix = Some(fix.into());
        if row.latest == row.installed {
            row.note = Some("same version number, newer build".into());
        }
    }
    row
}

fn brew_path() -> Option<String> {
    if have("brew") {
        return Some("brew".into());
    }
    let p = "/home/linuxbrew/.linuxbrew/bin/brew";
    Path::new(p).exists().then(|| p.to_string())
}

/// Outdated Homebrew formulae and casks.
pub fn brew() -> Vec<Row> {
    let Some(brew) = brew_path() else { return vec![] };
    let json = match run(180, &brew, &["outdated", "--json=v2"]) {
        Ok(s) => s,
        Err(e) => return vec![Row::error("Homebrew", "brew", e)],
    };
    let v: serde_json::Value = match serde_json::from_str(&json) {
        Ok(v) => v,
        Err(e) => return vec![Row::error("Homebrew", "brew", e.to_string())],
    };
    let mut rows = vec![];
    for (key, kind, flag) in [("formulae", "brew", ""), ("casks", "brew cask", "--cask ")] {
        for item in v[key].as_array().into_iter().flatten() {
            let name = item["name"].as_str().unwrap_or("?");
            let installed = match &item["installed_versions"] {
                serde_json::Value::Array(a) => a.last().and_then(|x| x.as_str()).unwrap_or("?").to_string(),
                serde_json::Value::String(s) => s.clone(),
                _ => "?".into(),
            };
            let latest = item["current_version"].as_str().unwrap_or("newer");
            let mut row = Row::new(name, kind).fix(format!("brew upgrade {flag}{name}"));
            row.installed = Some(installed);
            row.latest = Some(latest.to_string());
            row.status = Status::Update;
            rows.push(row);
        }
    }
    if rows.is_empty() {
        let mut row = Row::new("Homebrew packages", "brew");
        row.status = Status::UpToDate;
        row.installed = Some("all current".into());
        rows.push(row);
    }
    rows
}

/// Pending package updates inside each Distrobox container. This starts stopped containers.
pub fn distrobox() -> Vec<Row> {
    if !have("distrobox") {
        return vec![];
    }
    let list = match run(30, "distrobox", &["list", "--no-color"]) {
        Ok(s) => s,
        Err(e) => return vec![Row::error("Distrobox", "distrobox", e)],
    };
    let boxes: Vec<String> = list
        .lines()
        .skip(1)
        .filter_map(|l| l.split('|').nth(1).map(|n| n.trim().to_string()))
        .filter(|n| !n.is_empty())
        .collect();
    let script = "if command -v dnf >/dev/null; then dnf -q check-update --refresh; \
                  elif command -v apt >/dev/null; then apt list --upgradable 2>/dev/null; \
                  elif command -v pacman >/dev/null; then pacman -Qu; fi";
    std::thread::scope(|s| {
        let handles: Vec<_> = boxes
            .iter()
            .map(|b| s.spawn(move || distrobox_one(b, script)))
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    })
}

fn distrobox_one(name: &str, script: &str) -> Row {
    let kind = "distrobox";
    let label = format!("{name} (container)");
    let out = match run_raw(600, "distrobox", &["enter", name, "--", "sh", "-c", script]) {
        Ok(o) => o,
        Err(e) => return Row::error(label, kind, e),
    };
    let text = String::from_utf8_lossy(&out.stdout);
    // dnf: "name.arch  version  repo"; apt: "name/suite version arch [...]"; pacman: "name old -> new"
    let pkgs: Vec<String> = text
        .lines()
        .filter(|l| l.split_whitespace().count() >= 3 && !l.starts_with(' ') && !l.contains("Listing") && !l.starts_with("Obsoleting"))
        .filter_map(|l| l.split_whitespace().next())
        .map(|p| p.split(['/']).next().unwrap_or(p))
        .map(|p| p.rsplit_once('.').map(|(n, _)| n).unwrap_or(p).to_string())
        .collect();
    let mut row = Row::new(label, kind);
    if pkgs.is_empty() {
        if !(out.status.success() || out.status.code() == Some(100)) {
            let err = String::from_utf8_lossy(&out.stderr);
            return Row::error(row.name, kind, err.trim().lines().last().unwrap_or("check failed").to_string());
        }
        row.status = Status::UpToDate;
    } else {
        row.status = Status::Update;
        row.latest = Some(format!("{} package updates", pkgs.len()));
        let shown: Vec<&str> = pkgs.iter().take(8).map(String::as_str).collect();
        let more = if pkgs.len() > 8 { format!(" and {} more", pkgs.len() - 8) } else { String::new() };
        row.note = Some(format!("{}{more}", shown.join(", ")));
        row.fix = Some(format!("distrobox upgrade {name}"));
    }
    row
}

/// AppImages in the scanned folders that the config doesn't already track.
pub fn appimages(dirs: &[PathBuf], claimed: &HashSet<PathBuf>, ignore: &HashSet<String>) -> Vec<Row> {
    let files: Vec<PathBuf> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("appimage")))
        .filter(|p| !claimed.contains(&p.canonicalize().unwrap_or_else(|_| p.clone())))
        .collect();
    std::thread::scope(|s| {
        let handles: Vec<_> = files.iter().map(|f| s.spawn(move || appimage_one(f))).collect();
        handles
            .into_iter()
            .filter_map(|h| h.join().ok())
            .filter(|r| !ignore.contains(&r.name.to_lowercase()))
            .collect()
    })
}

fn appimage_one(path: &Path) -> Row {
    let info = appimage::inspect(path);
    let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name = info.name.clone().unwrap_or_else(|| file.trim_end_matches(".AppImage").to_string());
    let kind = if info.self_updates { "appimage, may self-update" } else { "appimage" };
    let Some(repo) = info.github else {
        let mut row = Row::new(name, kind).note(format!(
            "{} has no update info inside. Add it to sources.toml with its GitHub repo or website.",
            path.display()
        ));
        row.installed = info.version;
        row.status = Status::NoSource;
        return row;
    };
    let release = match upstream::github(&repo) {
        Ok(r) => r,
        Err(e) => return Row::error(name, kind, e),
    };
    let row = Row::new(name, kind);
    let row = match info.version {
        Some(v) => row.versions(&v, &release.version, false),
        None => {
            let mut r = row;
            r.latest = Some(release.version.clone());
            r.note = Some("couldn't read the installed version".into());
            r
        }
    };
    if row.status == Status::Update {
        let hint = if info.self_updates { "Open the app to let it update itself. If it doesn't, download: " } else { "Download: " };
        row.fix(format!("{hint}{}", release.page))
    } else {
        row
    }
}
