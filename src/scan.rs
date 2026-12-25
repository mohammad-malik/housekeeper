//! Looks around this machine for things that need updates and have no app store behind them:
//! container images, firmware, Rust, npm programs, Proton builds, and programs unpacked by hand.
//! A checker returns no rows when its tool isn't installed.

use crate::config::App;
use crate::icons::desktop_value;
use crate::model::{Row, Status};
use crate::upstream;
use crate::util::{expand, have, home, rpmvercmp, run, run_raw, shell_quote};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Folders AppImages are usually kept in, scanned as well as `appimage_dirs`.
const APPIMAGE_DIRS: [&str; 6] = ["~/Applications", "~/AppImages", "~/Downloads", "~/Desktop", "~/bin", "~/.local/bin"];

/// The user's AppImage folders plus the usual ones, each once.
pub fn appimage_dirs(configured: &[String]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let all = configured.iter().map(String::as_str).chain(APPIMAGE_DIRS).map(expand);
    all.map(|d| d.canonicalize().unwrap_or(d)).filter(|d| seen.insert(d.clone())).collect()
}

// ── Programs with a menu entry ────────────────────────────────────────────────

/// A program started from the user's own menu entries (`~/.local/share/applications`).
struct Launcher {
    name: String,
    program: PathBuf,
}

fn launchers() -> Vec<Launcher> {
    let entries = std::fs::read_dir(expand("~/.local/share/applications")).into_iter().flatten().flatten();
    entries
        .filter(|e| e.path().extension().is_some_and(|x| x == "desktop"))
        .filter_map(|e| launcher(&std::fs::read_to_string(e.path()).ok()?))
        .collect()
}

fn launcher(text: &str) -> Option<Launcher> {
    if desktop_value(text, "NoDisplay").as_deref() == Some("true") {
        return None;
    }
    let program = PathBuf::from(exec_program(&desktop_value(text, "Exec")?)?);
    program.is_absolute().then_some(Launcher { name: desktop_value(text, "Name")?, program })
}

/// The program an `Exec=` line starts, past `env` and its settings.
pub fn exec_program(exec: &str) -> Option<String> {
    let mut rest = exec.trim();
    loop {
        let (word, tail) = match rest.strip_prefix('"') {
            Some(r) => r.split_once('"')?,
            None => rest.split_once(' ').unwrap_or((rest, "")),
        };
        let setting = !word.starts_with('/') && word.contains('=');
        if word != "env" && word != "/usr/bin/env" && !setting {
            return (!word.is_empty()).then(|| word.to_string());
        }
        rest = tail.trim_start();
    }
}

pub fn is_appimage(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("appimage"))
}

/// AppImages that menu entries point to, wherever they are.
pub fn launcher_appimages() -> Vec<PathBuf> {
    launchers().into_iter().map(|l| l.program).filter(|p| is_appimage(p) && p.is_file()).collect()
}

/// Programs in the home folder that nothing else here covers: menu entries and `~/.local/bin`
/// programs that no tracked app accounts for. Scripts are left out; they have no releases.
pub fn unknown_programs(apps: &[App]) -> Vec<Row> {
    let bin = std::fs::read_dir(expand("~/.local/bin")).into_iter().flatten().flatten().map(|e| Launcher {
        name: e.file_name().to_string_lossy().into_owned(),
        program: e.path(),
    });
    let own = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    let claimed: Vec<PathBuf> = apps.iter().flat_map(App::paths).collect();
    let mut seen = HashSet::new();
    launchers()
        .into_iter()
        .chain(bin)
        .filter_map(|l| {
            let real = l.program.canonicalize().ok()?;
            let mine = own.as_ref() == Some(&real) || real.file_name().is_some_and(|n| n == "housekeeper");
            // Outside the home folder the system image, Homebrew or Flatpak look after it.
            let covered = mine || is_appimage(&real) || !real.starts_with(home().canonicalize().ok()?) || is_claimed(&real, &claimed);
            (!covered && is_program(&real) && seen.insert(real.clone())).then(|| {
                let mut row = Row::new(l.name, "app").note(format!(
                    "Installed by hand at {}. Housekeeper doesn't know where its updates come from. Add it to sources.toml with its GitHub repo or website.",
                    real.display()
                ));
                row.status = Status::NoSource;
                row
            })
        })
        .collect()
}

/// Does a tracked app account for this program: the same file, or one in the app's own folder?
fn is_claimed(program: &Path, claimed: &[PathBuf]) -> bool {
    let shared: Vec<PathBuf> = ["~", "~/.local/bin", "~/bin"].into_iter().chain(APPIMAGE_DIRS).map(expand).map(|d| d.canonicalize().unwrap_or(d)).collect();
    claimed.iter().any(|c| c == program || c.parent().is_some_and(|d| !shared.iter().any(|s| s == d) && program.starts_with(d)))
}

fn is_program(p: &Path) -> bool {
    let mut head = [0u8; 4];
    std::fs::File::open(p).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok() && head == *b"\x7fELF"
}

// ── Podman containers ─────────────────────────────────────────────────────────

/// Containers you keep running that were made from a registry image, one row each (not Distrobox
/// or Toolbx ones). One that never starts by itself is a test or part of a project, not an app.
pub fn containers() -> Vec<Row> {
    if !have("podman") {
        return vec![];
    }
    let list = run(20, "podman", &["ps", "-a", "--format", "json"]).and_then(|s| serde_json::from_str::<Value>(&s).map_err(|e| e.to_string()));
    let list = match list {
        Ok(Value::Array(l)) => l,
        Ok(_) => return vec![],
        Err(e) => return vec![Row::error("Containers", "container", e)],
    };
    let kept = ["--filter", "restart-policy=always", "--filter", "restart-policy=unless-stopped"];
    let kept = match run(20, "podman", &[&["ps", "-a", "--no-trunc", "--format", "{{.ID}}"][..], &kept].concat()) {
        Ok(ids) => ids,
        Err(e) => return vec![Row::error("Containers", "container", e)],
    };
    std::thread::scope(|s| {
        let jobs: Vec<_> = list.iter().filter(|c| is_kept(c, &kept)).filter_map(app_container).map(|c| s.spawn(move || container(&c))).collect();
        jobs.into_iter().filter_map(|j| j.join().ok()).collect()
    })
}

struct Container {
    name: String,
    image: String,
    image_id: String,
}

/// Does this container start by itself: by its restart policy (its id is in `kept`) or a systemd unit?
fn is_kept(c: &Value, kept: &str) -> bool {
    c["Labels"]["PODMAN_SYSTEMD_UNIT"].is_string() || c["Id"].as_str().is_some_and(|id| kept.lines().any(|k| k.trim() == id))
}

fn app_container(c: &Value) -> Option<Container> {
    let label = |k: &str| c["Labels"][k].as_str();
    if label("manager") == Some("distrobox") || label("com.github.containers.toolbox").is_some() || c["IsInfra"] == true {
        return None;
    }
    let image = c["Image"].as_str()?.to_string();
    // Built here, or fixed to one digest: there is nothing newer to pull.
    // An image with no name is written as its id.
    let id = image.len() >= 12 && image.bytes().all(|b| b.is_ascii_hexdigit());
    if image.is_empty() || id || image.starts_with("localhost/") || image.contains('@') {
        return None;
    }
    Some(Container { name: c["Names"][0].as_str()?.to_string(), image, image_id: c["ImageID"].as_str().unwrap_or_default().to_string() })
}

fn container(c: &Container) -> Row {
    let local = run(20, "podman", &["image", "inspect", &c.image]).and_then(|s| serde_json::from_str::<Value>(&s).map_err(|e| e.to_string()));
    let local = match local {
        Ok(v) => v[0].clone(),
        Err(e) => return Row::error(&c.name, "container", e),
    };
    let digests: Vec<&str> =
        local["RepoDigests"].as_array().into_iter().flatten().filter_map(|d| d.as_str()?.split_once('@').map(|(_, d)| d)).collect();
    match upstream::oci_inspect(&c.image, &digests) {
        Ok(remote) => container_row(c, &local, &digests, &remote.digest, remote.version),
        Err(e) => Row::error(&c.name, "container", e),
    }
}

fn container_row(c: &Container, local: &Value, digests: &[&str], remote: &str, remote_version: Option<String>) -> Row {
    let version = local["Labels"]["org.opencontainers.image.version"].as_str().map(crate::util::strip_v);
    let mut row = Row::new(&c.name, "container");
    row.installed = version.clone().or(Some("current image".into()));
    if !digests.contains(&remote) {
        row.status = Status::Update;
        row.latest = remote_version.as_deref().map(crate::util::strip_v).or(Some("newer image".into()));
        row.note = Some("This downloads the new image. Recreate the container afterwards to start using it.".into());
        return row.fix(format!("podman pull {}", shell_quote(&c.image)));
    }
    if !c.image_id.is_empty() && local["Id"].as_str().is_some_and(|id| id != c.image_id) {
        row.status = Status::Update;
        row.installed = Some("older image".into());
        row.latest = version.or(Some("newer image".into()));
        return row.fix("Recreate this container the way you made it. The new image is already downloaded.");
    }
    row.status = Status::UpToDate;
    row
}

// ── Firmware ──────────────────────────────────────────────────────────────────

pub fn firmware() -> Vec<Row> {
    if !have("fwupdmgr") {
        return vec![];
    }
    // Exits with 2 when there is nothing to update.
    match run_raw(60, "fwupdmgr", &["get-updates", "--json"]) {
        Ok(out) if matches!(out.status.code(), Some(0 | 2)) => firmware_rows(&String::from_utf8_lossy(&out.stdout)),
        Ok(out) => vec![Row::error("Firmware updates", "firmware", String::from_utf8_lossy(&out.stderr).trim().to_string())],
        Err(e) => vec![Row::error("Firmware updates", "firmware", e)],
    }
}

fn firmware_rows(json: &str) -> Vec<Row> {
    let v: Value = serde_json::from_str(json).unwrap_or_default();
    let mut rows: Vec<Row> = v["Devices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| {
            let mut row = Row::new(d["Name"].as_str()?, "firmware");
            row.installed = d["Version"].as_str().map(str::to_string);
            row.latest = Some(d["Releases"][0]["Version"].as_str()?.to_string());
            row.status = Status::Update;
            if d["Plugin"] == "uefi_dbx" {
                // Blocks old boot loaders: a computer with its own keys or a second system may not start after it.
                row.note = Some("Secure Boot's list of blocked boot loaders. If you use rEFInd, your own keys or a second system, it can stop them from starting, so Housekeeper has no button for it.".into());
                // With its ID: on its own the command updates every device.
                return Some(row.fix(format!("When you are sure, run `fwupdmgr update {}` in a terminal.", d["DeviceId"].as_str()?)));
            }
            Some(row.fix(format!("fwupdmgr update {}", d["DeviceId"].as_str()?)))
        })
        .collect();
    if rows.is_empty() {
        let mut row = Row::new("Firmware", "firmware");
        row.status = Status::UpToDate;
        row.installed = Some("all current".into());
        rows.push(row);
    }
    rows
}

// ── Rust and npm ──────────────────────────────────────────────────────────────

pub fn rustup() -> Vec<Row> {
    let local = expand("~/.cargo/bin/rustup");
    let prog = if local.is_file() { local.to_string_lossy().into_owned() } else { "rustup".into() };
    if !local.is_file() && !have("rustup") {
        return vec![];
    }
    // Exits with 100 when an update is waiting.
    let row = match run_raw(60, &prog, &["check"]) {
        Ok(out) => rust_row(&String::from_utf8_lossy(&out.stdout), &prog)
            .unwrap_or_else(|| Row::error("Rust", "rustup", String::from_utf8_lossy(&out.stderr).trim().to_string())),
        Err(e) => Row::error("Rust", "rustup", e),
    };
    vec![row]
}

fn rust_row(text: &str, prog: &str) -> Option<Row> {
    // "stable-x86_64-... - up to date: 1.100.1 (hash date)", "rustup - update available : 1.29.3 -> 1.29.4"
    let mut row = Row::new("Rust", "rustup");
    let mut waiting = vec![];
    for line in text.lines() {
        let Some((name, state)) = line.split_once(" - ") else { continue };
        let Some((what, versions)) = state.split_once(':') else { continue };
        let short = |v: &str| v.split_whitespace().next().unwrap_or("?").to_string();
        if what.trim().eq_ignore_ascii_case("up to date") {
            row.installed.get_or_insert(short(versions));
        } else if let Some((old, new)) = versions.split_once("->") {
            waiting.push((name.trim().to_string(), short(old), short(new)));
        }
    }
    if let Some((_, old, new)) = waiting.first() {
        row.status = Status::Update;
        (row.installed, row.latest) = (Some(old.clone()), Some(new.clone()));
        row.note = Some(waiting.iter().map(|(n, o, w)| format!("{n} {o} → {w}")).collect::<Vec<_>>().join(", "));
        return Some(row.fix(format!("{} update", shell_quote(prog))));
    }
    row.installed.is_some().then(|| {
        row.status = Status::UpToDate;
        row
    })
}

/// Programs installed with `npm install -g`.
pub fn npm() -> Vec<Row> {
    let brewed = "/home/linuxbrew/.linuxbrew/bin/npm";
    let prog = if have("npm") { "npm" } else { brewed };
    if prog == brewed && !Path::new(brewed).is_file() {
        return vec![];
    }
    // Exits with 1 when something is outdated.
    match run_raw(60, prog, &["outdated", "-g", "--json"]) {
        Ok(out) => npm_rows(&String::from_utf8_lossy(&out.stdout), prog)
            .unwrap_or_else(|| vec![Row::error("npm programs", "npm", String::from_utf8_lossy(&out.stderr).trim().to_string())]),
        Err(e) => vec![Row::error("npm programs", "npm", e)],
    }
}

fn npm_rows(json: &str, prog: &str) -> Option<Vec<Row>> {
    let v: Value = serde_json::from_str(json.trim()).ok()?;
    if v.get("error").is_some() {
        return None;
    }
    let rows = v.as_object()?.iter().filter_map(|(name, p)| {
        let row = Row::new(name, "npm").versions(p["current"].as_str()?, p["latest"].as_str()?, false);
        (row.status == Status::Update).then(|| row.fix(format!("{prog} install -g {}", shell_quote(&format!("{name}@latest")))))
    });
    Some(rows.collect())
}

// ── Proton builds kept by ProtonPlus ──────────────────────────────────────────

pub fn proton() -> Vec<Row> {
    let dirs = ["~/.local/share/Steam", "~/.var/app/com.valvesoftware.Steam/data/Steam"].map(|d| expand(d).join("compatibilitytools.d"));
    let records = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter_map(|e| serde_json::from_slice::<Value>(&std::fs::read(e.path().join(".protonplus")).ok()?).ok());
    records.filter_map(|r| proton_row(&r, |repo| upstream::github_latest(repo).map(|(v, _)| v))).collect()
}

fn proton_row(r: &Value, latest: impl FnOnce(&str) -> Result<String, String>) -> Option<Row> {
    // A build picked by version is kept on purpose; "latest" ones are meant to move.
    if r["install_mode"] != "latest" {
        return None;
    }
    let (name, tag) = (r["runner_title"].as_str()?, r["tag"].as_str()?);
    let repo = r["runner_endpoint"].as_str()?.strip_prefix("https://api.github.com/repos/")?.strip_suffix("/releases")?;
    let latest = match latest(repo) {
        Ok(v) => v,
        Err(e) => return Some(Row::error(name, "proton", e)),
    };
    let row = Row::new(name, "proton").versions_by(tag, &latest, false, Some(rpmvercmp(tag, &latest)));
    let (launcher, runner) = (r["launcher_id"].as_str()?, r["provider_id"].as_str()?);
    if row.status != Status::Update {
        return Some(row);
    }
    Some(row.fix(format!("flatpak run com.vysp3r.ProtonPlus update {} {}", shell_quote(launcher), shell_quote(runner))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Action;

    #[test]
    fn finds_the_program_in_a_menu_entry() {
        assert_eq!(exec_program("\"/a b/App.AppImage\" %U").as_deref(), Some("/a b/App.AppImage"));
        assert_eq!(exec_program("env A=1 B=/x /opt/app --flag").as_deref(), Some("/opt/app"));
        assert_eq!(exec_program("steam steam://rungameid/1?a=b").as_deref(), Some("steam"));
        assert_eq!(exec_program("env"), None);
        let entry = |more: &str| format!("[Desktop Entry]\nName=X\nExec=/opt/x %U\n{more}");
        assert!(launcher(&entry("")).is_some());
        assert!(launcher(&entry("NoDisplay=true\n")).is_none());
    }

    #[test]
    fn a_tracked_app_claims_its_own_folder_only() {
        let home = home().canonicalize().unwrap_or(home());
        let claimed = [home.join(".local/share/sun/version"), home.join("Downloads/a.AppImage")];
        assert!(is_claimed(&home.join(".local/share/sun/sun"), &claimed));
        assert!(!is_claimed(&home.join("Downloads/other"), &claimed), "a shared folder isn't one app's");
        assert!(!is_claimed(&home.join(".local/opt/x/bin/x"), &claimed));
    }

    #[test]
    fn containers_pull_then_ask_to_be_recreated() {
        let ps = serde_json::json!({"Names": ["web"], "Image": "ghcr.io/a/web:latest", "ImageID": "new", "Labels": null});
        let c = app_container(&ps).unwrap();
        let local = serde_json::json!({"Id": "new", "Labels": {"org.opencontainers.image.version": "v1.2"}});
        let row = container_row(&c, &local, &["sha256:a"], "sha256:a", None);
        assert_eq!((row.status, row.installed.as_deref()), (Status::UpToDate, Some("1.2")));
        let row = container_row(&c, &local, &["sha256:a"], "sha256:b", Some("v1.3".into()));
        assert_eq!(row.action(), Action::Run("podman pull 'ghcr.io/a/web:latest'".into()));
        // Pulled, but the container still runs the old image.
        let row = container_row(&Container { image_id: "old".into(), ..c }, &local, &["sha256:a"], "sha256:a", None);
        assert_eq!((row.status, row.action()), (Status::Update, Action::None));

        let mut boxed = ps.clone();
        boxed["Labels"] = serde_json::json!({"manager": "distrobox"});
        assert!(app_container(&boxed).is_none());
    }

    #[test]
    fn only_containers_that_start_by_themselves_are_apps() {
        let c = |id: &str, labels: Value| serde_json::json!({"Id": id, "Names": ["x"], "Image": "docker.io/library/redis:7", "Labels": labels});
        assert!(is_kept(&c("aa11", Value::Null), "bb22\naa11\n"));
        assert!(!is_kept(&c("aa11", Value::Null), "bb22\n"), "a project's test database");
        assert!(is_kept(&c("aa11", serde_json::json!({"PODMAN_SYSTEMD_UNIT": "web.service"})), ""));
        let unnamed = serde_json::json!({"Names": ["mig"], "Image": "696ef925f118", "Labels": null});
        assert!(app_container(&unnamed).is_none(), "an image with no name has nowhere to update from");
    }

    #[test]
    fn secure_boot_list_has_no_button() {
        let json = r#"{"Devices":[
            {"Name":"UEFI dbx","Plugin":"uefi_dbx","DeviceId":"1","Version":"1","Releases":[{"Version":"3"},{"Version":"2"}]},
            {"Name":"SSD","Plugin":"nvme","DeviceId":"2","Version":"1","Releases":[{"Version":"2"}]}]}"#;
        let rows = firmware_rows(json);
        assert_eq!((rows[0].latest.as_deref(), rows[0].action()), (Some("3"), Action::None));
        assert!(rows[0].fix.as_deref().unwrap().contains("`fwupdmgr update 1`"), "the command names this device only");
        assert_eq!(rows[1].action(), Action::Terminal("fwupdmgr update 2".into()));
        assert_eq!(firmware_rows(r#"{"Devices":[]}"#)[0].status, Status::UpToDate);
    }

    #[test]
    fn reads_rustup_and_npm() {
        let r = rust_row("stable-x86_64 - up to date: 1.100.1 (20ddd 2026-11-25)\nrustup - update available : 1.29.3 -> 1.29.4\n", "/r").unwrap();
        assert_eq!((r.status, r.installed.as_deref(), r.latest.as_deref()), (Status::Update, Some("1.29.3"), Some("1.29.4")));
        let r = rust_row("stable-x86_64 - Up to date : 1.100.1 (20ddd)\n", "/r").unwrap();
        assert_eq!((r.status, r.installed.as_deref()), (Status::UpToDate, Some("1.100.1")));
        assert!(rust_row("", "/r").is_none());

        let rows = npm_rows(r#"{"@a/b":{"current":"1.0.0","wanted":"1.0.0","latest":"1.1.0"}}"#, "npm").unwrap();
        assert_eq!(rows[0].fix.as_deref(), Some("npm install -g '@a/b@latest'"));
        assert!(npm_rows("{}", "npm").unwrap().is_empty());
        assert!(npm_rows(r#"{"error":{"code":"E"}}"#, "npm").is_none());
    }

    #[test]
    fn proton_builds_follow_latest() {
        let mut r = serde_json::json!({"runner_endpoint": "https://api.github.com/repos/o/r/releases", "runner_title": "Proton-GE",
            "tag": "GE-Proton11-9", "provider_id": "proton-ge", "launcher_id": "steam-system", "install_mode": "latest"});
        let row = proton_row(&r, |repo| { assert_eq!(repo, "o/r"); Ok("GE-Proton11-19".into()) }).unwrap();
        assert_eq!(row.fix.as_deref(), Some("flatpak run com.vysp3r.ProtonPlus update steam-system proton-ge"));
        assert_eq!(proton_row(&r, |_| Ok("GE-Proton11-9".into())).unwrap().status, Status::UpToDate);
        r["install_mode"] = "specific".into();
        assert!(proton_row(&r, |_| Ok("GE-Proton11-19".into())).is_none());
    }
}
