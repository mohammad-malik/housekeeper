//! Checks that need no setup: Flatpak, the rpm-ostree system image, Homebrew,
//! Distrobox containers and AppImages in the scanned folders.

use crate::appimage;
use crate::model::{Row, Status};
use crate::upstream;
use crate::util::{have, run, run_raw};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Every installed Flatpak app, plus one row per installation for runtimes.
/// Apps whose remote is gone or disabled (installed from a .flatpak file) can't be
/// updated by Flatpak; those are reported unless the config tracks them (`claimed`).
pub fn flatpak(claimed: &HashSet<String>, ignore: &HashSet<String>) -> Vec<Row> {
    if !have("flatpak") {
        return vec![];
    }
    let mut rows = vec![];
    for scope in ["--user", "--system"] {
        let label = &scope[2..];
        let kind = format!("flatpak {label}");
        let fail = |e: String| Row::error(format!("Flatpak ({label})"), kind.clone(), e);
        let list = match run(30, "flatpak", &["list", "--app", scope, "--columns=application,name,version,origin,branch"]) {
            Ok(s) => s,
            Err(e) => {
                rows.push(fail(e));
                continue;
            }
        };
        // Nothing at all installed this way (apps or runtimes): skip the scope.
        if list.trim().is_empty() && run(30, "flatpak", &["list", scope, "--columns=application"]).is_ok_and(|l| l.trim().is_empty()) {
            continue;
        }
        // Remotes Flatpak can pull from. Anything else (sideloaded bundles, deleted remotes) can't update.
        let remotes = match run(30, "flatpak", &["remotes", scope, "--show-disabled", "--columns=name,url,options"]) {
            Ok(s) => s,
            Err(e) => {
                rows.push(fail(e));
                continue;
            }
        };
        let live: HashSet<&str> = remotes
            .lines()
            .map(|l| l.split('\t').map(str::trim).collect::<Vec<_>>())
            .filter(|c| c.len() >= 2 && !c[1].is_empty() && !c.get(2).is_some_and(|o| o.contains("disabled")))
            .map(|c| c[0])
            .collect();
        // Apps and runtimes with updates, by (id, branch).
        let updates = match run(120, "flatpak", &["remote-ls", "--updates", scope, "--columns=application,branch,version"]) {
            Ok(s) => s,
            Err(e) => {
                rows.push(fail(e));
                continue;
            }
        };
        let mut latest: HashMap<(&str, &str), &str> = HashMap::new();
        for l in updates.lines() {
            let c: Vec<&str> = l.split('\t').map(str::trim).collect();
            if let [id, branch, rest @ ..] = &c[..] {
                if !id.is_empty() {
                    latest.insert((*id, *branch), rest.first().copied().unwrap_or(""));
                }
            }
        }
        let mut apps: HashSet<&str> = HashSet::new();
        for line in list.lines() {
            let c: Vec<&str> = line.split('\t').map(str::trim).collect();
            let [id, name, version, origin, branch] = c[..] else { continue };
            apps.insert(id);
            if claimed.contains(id) || ignore.contains(&id.to_lowercase()) || ignore.contains(&name.to_lowercase()) {
                continue;
            }
            let mut row = Row::new(name, kind.clone());
            row.icon = crate::icons::flatpak(id, label == "user");
            row.installed = Some(version.to_string()).filter(|v| !v.is_empty());
            if !live.contains(origin) {
                row.status = Status::NoSource;
                row.note = Some(format!(
                    "{id} came from a .flatpak file or a removed remote ({origin}), so nothing updates it. Add it to sources.toml."
                ));
            } else if let Some(new) = latest.get(&(id, branch)) {
                row.status = Status::Update;
                row.latest = Some(if new.is_empty() { "newer build".into() } else { new.to_string() });
                row.fix = Some(format!("flatpak update {scope} -y {id}//{branch}"));
            } else {
                row.status = Status::UpToDate;
                row.latest = row.installed.clone();
            }
            rows.push(row);
        }
        // Runtimes, extensions and drivers (such as the GL driver that must match the host).
        let mut pending: Vec<(&str, &str)> = latest.keys().filter(|(id, _)| !apps.contains(id)).copied().collect();
        pending.sort_unstable();
        let mut runtimes: Vec<&str> = pending.iter().map(|(id, _)| *id).collect();
        runtimes.dedup();
        let mut row = Row::new(format!("Flatpak runtimes ({label})"), kind.clone());
        if runtimes.is_empty() {
            row.status = Status::UpToDate;
            row.installed = Some("all current".into());
        } else {
            row.status = Status::Update;
            // Count every branch that updates (the fix updates them all), not just the distinct names.
            row.latest = Some(plural(pending.len(), "update"));
            // Each pending branch, so the list matches the count.
            let named: Vec<String> = pending.iter().map(|(id, branch)| format!("{id} {branch}")).collect();
            row.note = Some(list_some(&named));
            // Only these refs, so apps (including ignored ones) aren't updated along the way.
            let refs: Vec<String> = pending.iter().map(|(id, branch)| format!("{id}//{branch}")).collect();
            row.fix = Some(format!("flatpak update {scope} -y {}", refs.join(" ")));
        }
        rows.push(row);
    }
    rows
}

/// "a, b, c and 4 more".
fn list_some<S: AsRef<str>>(items: &[S]) -> String {
    let shown: Vec<&str> = items.iter().take(8).map(AsRef::as_ref).collect();
    let more = if items.len() > 8 { format!(" and {} more", items.len() - 8) } else { String::new() };
    format!("{}{more}", shown.join(", "))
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
    let status = match run(30, "rpm-ostree", &["status", "--json"])
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).map_err(|e| format!("rpm-ostree status: {e}")))
    {
        Ok(v) => v,
        Err(e) => return vec![Row::error(name, "system", e)],
    };
    let deployments = status["deployments"].as_array().cloned().unwrap_or_default();
    let Some(booted) = deployments.iter().find(|d| d["booted"] == true).cloned() else {
        return vec![Row::error(name, "system", "rpm-ostree reports no booted deployment")];
    };
    let staged = pending(&deployments);
    let version = |d: &serde_json::Value| d["version"].as_str().map(str::to_string);
    // Only the system image: Bazzite's `ujust update` also updates Flatpaks, Homebrew and containers,
    // which have their own rows.
    let fix = "rpm-ostree upgrade";

    // Image-based systems (Bazzite, Bluefin...): `rpm-ostree upgrade --check` misses new
    // images, so ask the registry directly and compare digests.
    if let Some(image) = booted["container-image-reference"].as_str().and_then(registry_image) {
        if have("skopeo") {
            let Some(digest) = booted["container-image-reference-digest"].as_str().filter(|d| !d.is_empty()) else {
                return vec![Row::error(name, "system", "rpm-ostree doesn't list the running image's digest")];
            };
            let staged = staged.as_ref().map(|s| Image {
                // A pending deployment without a digest (packages only) keeps the booted image.
                digest: s["container-image-reference-digest"].as_str().unwrap_or(digest).to_string(),
                version: version(s),
            });
            let booted = Image { digest: digest.to_string(), version: version(&booted) };
            return vec![image_check(name, image, &booted, staged.as_ref(), fix)];
        }
    }

    let out = match run_raw(180, "rpm-ostree", &["upgrade", "--check"]) {
        Ok(o) => o,
        Err(e) => return vec![Row::error(name, "system", e)],
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut row = Row::new(name, "system");
    row.installed = version(&booted);
    // rpm-ostree exits 77 when there is nothing new.
    if out.status.code() == Some(77) || text.contains("No updates available") {
        row.status = Status::UpToDate;
        row.latest = row.installed.clone();
        if let Some(s) = &staged {
            row.status = Status::Update;
            row.latest = version(s).or(Some("staged update".into()));
            row.fix = Some(restart_text(row.latest.as_deref()));
        }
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

/// A new deployment the next boot will use: a staged one, or a finalized one listed first
/// (rpm-ostree lists the next boot first) that is newer than the running one. An older one
/// listed first is a rollback, not an update.
fn pending(deployments: &[serde_json::Value]) -> Option<serde_json::Value> {
    let booted_time = deployments.iter().find(|d| d["booted"] == true).and_then(|d| d["timestamp"].as_u64());
    deployments
        .iter()
        .find(|d| d["staged"] == true)
        .or_else(|| {
            deployments.first().filter(|d| {
                d["booted"] != true && matches!((d["timestamp"].as_u64(), booted_time), (Some(t), Some(b)) if t > b)
            })
        })
        .cloned()
}

/// The registry image in an rpm-ostree image reference, e.g.
/// "ostree-image-signed:docker://ghcr.io/ublue-os/bazzite:stable" or
/// "ostree-unverified-registry:ghcr.io/ublue-os/bazzite:stable" -> "ghcr.io/ublue-os/bazzite:stable".
fn registry_image(reference: &str) -> Option<&str> {
    if let Some((_, image)) = reference.split_once("docker://") {
        return Some(image);
    }
    let rest = reference
        .strip_prefix("ostree-unverified-registry:")
        .or_else(|| reference.strip_prefix("ostree-image-signed:registry:"))
        .or_else(|| reference.strip_prefix("ostree-unverified-image:registry:"))
        .or_else(|| reference.strip_prefix("ostree-remote-registry:").and_then(|r| r.split_once(':').map(|(_, i)| i)))
        .or_else(|| {
            reference
                .strip_prefix("ostree-remote-image:")
                .and_then(|r| r.split_once(':'))
                .and_then(|(_, i)| i.strip_prefix("registry:"))
        });
    rest.filter(|i| !i.is_empty())
}

/// Is a new system deployment waiting for a restart? Layered RPMs installed into it
/// only show up in `rpm -q` after that restart.
pub fn restart_pending() -> bool {
    Path::new("/run/ostree-booted").exists()
        && run(30, "rpm-ostree", &["status", "--json"])
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|v| v["deployments"].as_array().map(|d| pending(d).is_some()))
            .unwrap_or(false)
}

struct Image {
    digest: String,
    version: Option<String>,
}

/// "1 update", "3 updates".
fn plural(n: usize, what: &str) -> String {
    if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") }
}

/// Prose, so the GUI shows no button: a restart is the user's call.
fn restart_text(version: Option<&str>) -> String {
    match version {
        Some(v) => format!("Restart the computer to finish installing {v}. It is already downloaded."),
        None => "Restart the computer to finish installing the update. It is already downloaded.".into(),
    }
}

fn image_check(name: String, image: &str, booted: &Image, staged: Option<&Image>, fix: &str) -> Row {
    let url = format!("docker://{image}");
    let json = match run(90, "skopeo", &["inspect", "--no-tags", &url]) {
        Ok(s) => s,
        Err(e) => return Row::error(name, "system", e),
    };
    let v: serde_json::Value = match serde_json::from_str(&json) {
        Ok(v) => v,
        Err(e) => return Row::error(name, "system", format!("skopeo printed bad JSON: {e}")),
    };
    let Some(remote_digest) = v["Digest"].as_str().filter(|d| !d.is_empty()) else {
        return Row::error(name, "system", format!("the registry gave no digest for {image}"));
    };
    let remote_version = v["Labels"]["org.opencontainers.image.version"].as_str().map(str::to_string);
    let mut row = Row::new(name, "system");
    row.installed = booted.version.clone();
    image_status(&mut row, remote_digest, remote_version, booted, staged, fix);
    row
}

fn image_status(row: &mut Row, remote: &str, remote_version: Option<String>, booted: &Image, staged: Option<&Image>, fix: &str) {
    if remote == booted.digest {
        row.status = Status::UpToDate;
        row.latest = row.installed.clone();
        if staged.is_some_and(|s| s.digest != booted.digest) {
            row.note = Some("A different image is staged for the next restart.".into());
        }
        return;
    }
    row.status = Status::Update;
    if let Some(s) = staged.filter(|s| s.digest == remote) {
        row.latest = s.version.clone().or(remote_version).or(Some("newer image".into()));
        row.fix = Some(restart_text(row.latest.as_deref()));
        return;
    }
    row.latest = remote_version.or_else(|| Some("newer image".into()));
    row.fix = Some(fix.into());
    if staged.is_some_and(|s| s.digest != booted.digest) {
        row.note = Some("The update waiting for a restart is already out of date.".into());
    } else if row.latest == row.installed {
        row.note = Some("same version number, newer build".into());
    }
}

fn brew_path() -> Option<String> {
    if have("brew") {
        return Some("brew".into());
    }
    let p = "/home/linuxbrew/.linuxbrew/bin/brew";
    Path::new(p).is_file().then(|| p.to_string())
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
        Err(e) => return vec![Row::error("Homebrew", "brew", format!("brew printed bad JSON: {e}"))],
    };
    let mut rows = vec![];
    for (key, kind, flag) in [("formulae", "brew", ""), ("casks", "brew cask", "--cask ")] {
        for item in v[key].as_array().into_iter().flatten() {
            let Some(name) = item["name"].as_str() else { continue };
            let installed = match &item["installed_versions"] {
                serde_json::Value::Array(a) => a.last().and_then(|x| x.as_str()).map(str::to_string),
                serde_json::Value::String(s) => Some(s.clone()),
                _ => None,
            };
            let mut row = Row::new(name, kind);
            row.installed = installed;
            row.latest = Some(item["current_version"].as_str().unwrap_or("newer").to_string());
            row.status = Status::Update;
            if item["pinned"] == true {
                row.note = Some(format!("pinned: run `{brew} unpin {name}` to allow the update"));
            } else {
                row.fix = Some(format!("{brew} upgrade {flag}{name}"));
            }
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
    std::thread::scope(|s| {
        let handles: Vec<_> = boxes.iter().map(|b| (b, s.spawn(move || distrobox_one(b)))).collect();
        handles
            .into_iter()
            .map(|(b, h)| h.join().unwrap_or_else(|_| Row::error(format!("{b} (container)"), "distrobox", "check crashed")))
            .collect()
    })
}

/// Prints a marker naming the package manager, so start-up chatter before it is ignored.
const BOX_SCRIPT: &str = "\
if command -v dnf >/dev/null 2>&1; then echo '@@upcheck dnf'; dnf -q check-update --refresh; s=$?; [ $s -eq 100 ] && s=0; exit $s; \
elif command -v apt >/dev/null 2>&1; then sudo -n apt-get update -qq --error-on=any >/dev/null 2>&1 || stale=1; echo '@@upcheck apt'; \
[ -n \"$stale\" ] && echo '@@stale'; apt list --upgradable 2>/dev/null; \
elif command -v checkupdates >/dev/null 2>&1; then echo '@@upcheck pacman'; checkupdates; s=$?; [ $s -eq 2 ] && s=0; exit $s; \
elif command -v pacman >/dev/null 2>&1; then echo '@@upcheck pacman'; echo '@@stale'; pacman -Qu; s=$?; [ $s -eq 1 ] && s=0; exit $s; \
else echo '@@upcheck none'; fi";

fn distrobox_one(name: &str) -> Row {
    let kind = "distrobox";
    let label = format!("{name} (container)");
    let out = match run_raw(600, "distrobox", &["enter", name, "--", "sh", "-c", BOX_SCRIPT]) {
        Ok(o) => o,
        Err(e) => return Row::error(label, kind, e),
    };
    let text = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Row::error(label, kind, err.trim().lines().last().unwrap_or("check failed").to_string());
    }
    let pkgs = match box_packages(&text) {
        Ok(p) => p,
        Err(e) => return Row::error(label, kind, e),
    };
    // apt without a refresh, or pacman without `checkupdates`, reads package lists saved at the last refresh.
    let stale = text.lines().any(|l| l.trim() == "@@stale");
    if stale && pkgs.is_empty() {
        return Row::error(label, kind, stale_reason(&text));
    }
    let mut row = Row::new(label, kind);
    if pkgs.is_empty() {
        row.status = Status::UpToDate;
    } else {
        row.status = Status::Update;
        row.latest = Some(plural(pkgs.len(), "update"));
        row.note = Some(list_some(&pkgs));
        row.fix = Some(format!("distrobox upgrade {name}"));
    }
    if stale {
        let n = stale_reason(&text);
        row.note = Some(row.note.take().map_or(n.to_string(), |old| format!("{old}. Only partly checked: {n}.")));
        row.partial = true;
    }
    row
}

/// Why a container's package lists couldn't be refreshed, by package manager.
fn stale_reason(text: &str) -> &'static str {
    if text.lines().any(|l| l.trim() == "@@upcheck pacman") {
        "Arch needs pacman-contrib (for checkupdates) in this container to see new updates"
    } else {
        "couldn't refresh the package lists (a mirror is down, or sudo needs a password), so updates may be waiting"
    }
}

/// Package names from the script's output, by package manager.
fn box_packages(text: &str) -> Result<Vec<String>, String> {
    let mut lines = text.lines().skip_while(|l| !l.starts_with("@@upcheck "));
    let manager = lines.next().and_then(|l| l.strip_prefix("@@upcheck ")).ok_or("container gave no answer")?.trim();
    let mut pkgs: Vec<String> = vec![];
    for line in lines {
        let cols: Vec<&str> = line.split_whitespace().collect();
        let name = match manager {
            // "name.arch  version  repo"; an "Obsoleting packages" section follows.
            "dnf" if line.starts_with("Obsoleting") => break,
            "dnf" if cols.len() >= 3 && !line.starts_with(' ') => cols[0].rsplit_once('.').map(|(n, _)| n),
            // "name/suite version arch [upgradable from: ...]"
            "apt" if cols.len() >= 3 && cols[0].contains('/') => cols[0].split('/').next(),
            // "name old -> new"
            "pacman" if cols.len() >= 4 && cols[2] == "->" => Some(cols[0]),
            "none" => return Err("no dnf, apt or pacman in this container".into()),
            _ => None,
        };
        if let Some(n) = name.filter(|n| !n.is_empty()) {
            pkgs.push(n.to_string());
        }
    }
    if manager == "none" {
        return Err("no dnf, apt or pacman in this container".into());
    }
    pkgs.sort();
    pkgs.dedup();
    Ok(pkgs)
}

/// AppImages in the scanned folders that the config doesn't already track.
pub fn appimages(dirs: &[PathBuf], claimed: &HashSet<PathBuf>, ignore: &HashSet<String>) -> Vec<Row> {
    let files: Vec<PathBuf> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("appimage")))
        .filter(|p| !claimed.contains(&p.canonicalize().unwrap_or_else(|_| p.clone())))
        .collect();
    if files.is_empty() {
        return vec![];
    }
    if !have("7z") {
        return vec![Row::error("AppImages", "appimage", "7z isn't installed, so upcheck can't look inside AppImages")];
    }
    std::thread::scope(|s| {
        let handles: Vec<_> = files.iter().map(|f| (f, s.spawn(move || appimage_one(f)))).collect();
        let mut rows: Vec<(&PathBuf, Row)> = handles
            .into_iter()
            .map(|(f, h)| {
                (f, h.join().unwrap_or_else(|_| Row::error(f.display().to_string(), "appimage", "check crashed")))
            })
            .filter(|(_, r)| !ignore.contains(&r.name.to_lowercase()))
            .collect();
        // Two copies of one app (an old download left beside a new one): name each by its file.
        let names: Vec<String> = rows.iter().map(|(_, r)| r.name.to_lowercase()).collect();
        for (f, r) in rows.iter_mut() {
            if names.iter().filter(|n| **n == r.name.to_lowercase()).count() > 1 {
                let file = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                r.name = format!("{} ({file})", r.name);
            }
        }
        rows.into_iter().map(|(_, r)| r).collect()
    })
}

fn appimage_one(path: &Path) -> Row {
    let mut row = appimage_row(path);
    row.icon = crate::icons::appimage(path);
    row
}

fn appimage_row(path: &Path) -> Row {
    let info = appimage::inspect(path);
    let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name = info.name.clone().unwrap_or_else(|| {
        let stem = file.len().checked_sub(".appimage".len()).map(|n| &file[..n]).unwrap_or(&file);
        stem.to_string()
    });
    let kind = if info.self_updates { "appimage, may self-update" } else { "appimage" };
    if let Some(e) = &info.error {
        let mut row = Row::error(name, kind, format!("couldn't read {}: {e}", path.display()));
        row.installed = info.version;
        return row;
    }
    let Some(repo) = info.github else {
        let mut row = Row::new(name, kind).note(format!(
            "{} has no update info inside. Add it to sources.toml with its GitHub repo or website.",
            path.display()
        ));
        row.installed = info.version;
        row.status = Status::NoSource;
        return row;
    };
    let (latest, page) = match upstream::github_latest(&repo) {
        Ok(r) => r,
        Err(e) => {
            let mut row = Row::error(name, kind, e);
            row.installed = info.version;
            return row;
        }
    };
    let row = Row::new(name, kind);
    let row = match info.version {
        Some(v) => row.versions(&v, &latest, false),
        None => {
            let mut r = row;
            r.latest = Some(crate::util::clean(&latest));
            r.note = Some("couldn't read the installed version".into());
            r
        }
    };
    if row.status == Status::Update {
        let hint = if info.self_updates { "Open the app to let it update itself. If it doesn't, download: " } else { "Download: " };
        row.fix(format!("{hint}{page}"))
    } else {
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_script_is_valid_shell() {
        let out = std::process::Command::new("sh").args(["-n", "-c", BOX_SCRIPT]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    fn img(d: &str, v: &str) -> Image {
        Image { digest: d.into(), version: Some(v.into()) }
    }

    fn status(remote: &str, staged: Option<&Image>) -> Row {
        let booted = img("sha256:old", "45.20261205");
        let mut row = Row::new("Bazzite system image", "system");
        row.installed = booted.version.clone();
        image_status(&mut row, remote, Some("45.20261207".into()), &booted, staged, "rpm-ostree upgrade");
        row
    }

    #[test]
    fn staged_image_asks_for_a_restart() {
        let staged = img("sha256:new", "45.20261207");
        let row = status("sha256:new", Some(&staged));
        assert_eq!(row.status, Status::Update);
        assert_eq!(row.latest.as_deref(), Some("45.20261207"));
        assert!(row.fix.as_deref().unwrap().starts_with("Restart the computer"));
        assert_eq!(row.action(), crate::model::Action::None);

        let row = status("sha256:newer", Some(&staged));
        assert_eq!(row.fix.as_deref(), Some("rpm-ostree upgrade"));

        let row = status("sha256:old", None);
        assert_eq!(row.status, Status::UpToDate);

        let row = status("sha256:new", None);
        assert_eq!(row.fix.as_deref(), Some("rpm-ostree upgrade"));
    }

    #[test]
    fn finds_pending_deployments() {
        let d = |staged: bool, booted: bool, t: u64| serde_json::json!({"staged": staged, "booted": booted, "timestamp": t});
        assert!(pending(&[d(true, false, 2), d(false, true, 1)]).is_some());
        assert!(pending(&[d(false, false, 2), d(false, true, 1)]).is_some()); // finalized, not staged
        assert!(pending(&[d(false, true, 2), d(false, false, 1)]).is_none()); // second one is the rollback
        assert!(pending(&[d(false, false, 1), d(false, true, 2)]).is_none()); // `rpm-ostree rollback` was run
    }

    #[test]
    fn reads_image_references() {
        assert_eq!(registry_image("ostree-image-signed:docker://ghcr.io/ublue-os/bazzite:stable"), Some("ghcr.io/ublue-os/bazzite:stable"));
        assert_eq!(registry_image("ostree-unverified-registry:ghcr.io/a/b:c"), Some("ghcr.io/a/b:c"));
        assert_eq!(registry_image("ostree-remote-registry:fedora:quay.io/a/b:c"), Some("quay.io/a/b:c"));
        assert_eq!(registry_image("ostree-image-signed:registry:ghcr.io/a/b"), Some("ghcr.io/a/b"));
        assert_eq!(registry_image("fedora:fedora/45/x86_64/silverblue"), None);
    }

    #[test]
    fn package_only_staging_is_not_called_out_of_date() {
        let same = img("sha256:old", "45.20261205");
        let row = status("sha256:new", Some(&same));
        assert_eq!(row.fix.as_deref(), Some("rpm-ostree upgrade"));
        assert_eq!(row.note, None);
    }

    #[test]
    fn parses_container_updates() {
        let dnf = "Starting container...\n@@upcheck dnf\n\nvim-enhanced.x86_64   2:9.1-1.fc45   updates\npython3.12.x86_64  3.12.8-1  updates\nObsoleting packages\nold.x86_64 1 updates\n";
        assert_eq!(box_packages(dnf).unwrap(), vec!["python3.12", "vim-enhanced"]);
        let apt = "@@upcheck apt\nListing...\nlibc6/stable 2.36-9 amd64 [upgradable from: 2.36-8]\n";
        assert_eq!(box_packages(apt).unwrap(), vec!["libc6"]);
        let pacman = "@@upcheck pacman\nlinux 6.1-1 -> 6.2-1\npython3.12 1 -> 2\n";
        assert_eq!(box_packages(pacman).unwrap(), vec!["linux", "python3.12"]);
        assert!(box_packages("@@upcheck dnf\n").unwrap().is_empty());
        assert!(box_packages("@@upcheck none\n").is_err());
        assert!(box_packages("Error: container failed\n").is_err());
    }
}
