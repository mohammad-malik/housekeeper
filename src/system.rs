//! Checks that need no setup: Flatpak, the rpm-ostree system image, Homebrew,
//! Distrobox containers and AppImages in the scanned folders.

use crate::appimage;
use crate::model::{Row, Status};
use crate::remove::Removal;
use crate::upstream;
use crate::util::{have, run, run_raw};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Every installed Flatpak app, plus one row per installation for runtimes,
/// and every installed app's version by ID (claimed ones too). The flag is true when both
/// installations were listed, so an ID missing from the map really isn't installed.
/// Apps whose remote is gone or disabled (installed from a .flatpak file) can't be
/// updated by Flatpak; those are reported unless the config tracks them (`claimed`).
pub fn flatpak_with_installed(
    claimed: &HashSet<String>,
    ignore: &HashSet<String>,
) -> (Vec<Row>, HashMap<String, Option<String>>, bool) {
    if !have("flatpak") {
        return (vec![], HashMap::new(), false);
    }
    // Both installations at once; each runs its three commands at once too.
    let scopes = std::thread::scope(|s| {
        let handles: Vec<_> = ["--user", "--system"]
            .into_iter()
            .map(|scope| (scope, s.spawn(move || flatpak_scope(scope, claimed, ignore))))
            .collect();
        handles
            .into_iter()
            .map(|(scope, h)| {
                h.join().unwrap_or_else(|_| {
                    let label = &scope[2..];
                    let row = Row::error(format!("Flatpak ({label})"), format!("flatpak {label}"), "check crashed");
                    Scope { rows: vec![row], installed: vec![], listed: false }
                })
            })
            .collect::<Vec<_>>()
    });
    let mut rows = vec![];
    let mut installed: HashMap<String, Option<String>> = HashMap::new();
    let mut ok = true;
    for scope in scopes {
        rows.extend(scope.rows);
        for (id, version) in scope.installed {
            installed.entry(id).or_insert(version);
        }
        ok &= scope.listed;
    }
    (rows, installed, ok)
}

/// One Flatpak installation's rows and installed apps.
struct Scope {
    rows: Vec<Row>,
    /// (ID, version) for every installed app.
    installed: Vec<(String, Option<String>)>,
    /// `flatpak list --app` worked, so `installed` is complete.
    listed: bool,
}

fn flatpak_scope(scope: &str, claimed: &HashSet<String>, ignore: &HashSet<String>) -> Scope {
    let label = &scope[2..];
    let kind = format!("flatpak {label}");
    let fail = |e: String| Row::error(format!("Flatpak ({label})"), kind.clone(), e);
    let mut out = Scope { rows: vec![], installed: vec![], listed: false };
    // The three lists don't depend on each other: run them together. `remote-ls` (network) is the slow one.
    // Ask only for application + branch first: adding `version` forces flatpak to parse the full
    // AppStream XML (~750 ms of CPU per scope) even when nothing needs updating.
    let (list, remotes, updates) = std::thread::scope(|s| {
        let remotes = s.spawn(|| run(30, "flatpak", &["remotes", scope, "--show-disabled", "--columns=name,url,options"]));
        let updates = s.spawn(|| run(120, "flatpak", &["remote-ls", "--updates", scope, "--columns=application,branch"]));
        let list = run(30, "flatpak", &["list", "--app", scope, "--columns=application,name,version,origin,branch"]);
        let crashed = || Err("flatpak check crashed".to_string());
        (list, remotes.join().unwrap_or_else(|_| crashed()), updates.join().unwrap_or_else(|_| crashed()))
    });
    // Errors are reported in the order the commands used to run in.
    let list = match list {
        Ok(s) => s,
        Err(e) => {
            out.rows.push(fail(e));
            return out;
        }
    };
    out.listed = true;
    for line in list.lines() {
        let c: Vec<&str> = line.split('\t').map(str::trim).collect();
        if let [id, _, version, ..] = c[..] {
            if !id.is_empty() {
                out.installed.push((id.to_string(), (!version.is_empty()).then(|| version.to_string())));
            }
        }
    }
    // Nothing at all installed this way (apps or runtimes): skip the scope. The other two
    // lists' errors don't matter then (they used to not run at all).
    if list.trim().is_empty() && run(30, "flatpak", &["list", scope, "--columns=application"]).is_ok_and(|l| l.trim().is_empty()) {
        return out;
    }
    // Remotes Flatpak can pull from. Anything else (sideloaded bundles, deleted remotes) can't update.
    let remotes = match remotes {
        Ok(s) => s,
        Err(e) => {
            out.rows.push(fail(e));
            return out;
        }
    };
    let live: HashSet<&str> = remotes
        .lines()
        .map(|l| l.split('\t').map(str::trim).collect::<Vec<_>>())
        .filter(|c| c.len() >= 2 && !c[1].is_empty() && !c.get(2).is_some_and(|o| o.contains("disabled")))
        .map(|c| c[0])
        .collect();
    // Apps and runtimes with updates, by (id, branch).
    let updates = match updates {
        Ok(s) => s,
        Err(e) => {
            out.rows.push(fail(e));
            return out;
        }
    };
    let mut latest: HashMap<(&str, &str), String> = HashMap::new();
    for l in updates.lines() {
        let c: Vec<&str> = l.split('\t').map(str::trim).collect();
        if let [id, branch, ..] = &c[..] {
            if !id.is_empty() {
                latest.insert((*id, *branch), String::new());
            }
        }
    }
    // Parse app rows once so we know whether any visible app actually has an update.
    let parsed_apps: Vec<[&str; 5]> = list
        .lines()
        .filter_map(|line| {
            let c: Vec<&str> = line.split('\t').map(str::trim).collect();
            let [id, name, version, origin, branch] = c[..] else { return None };
            Some([id, name, version, origin, branch])
        })
        .collect();
    let needs_versions = parsed_apps.iter().any(|&[id, name, _, origin, branch]| {
        !claimed.contains(id)
            && !ignore.contains(&id.to_lowercase())
            && !ignore.contains(&name.to_lowercase())
            && live.contains(origin)
            && latest.contains_key(&(id, branch))
    });
    // Only pay the AppStream XML parse cost when an app update actually exists (runtimes only show counts).
    let with_ver = if needs_versions {
        run(30, "flatpak", &["remote-ls", "--updates", "--cached", "--app", scope, "--columns=application,branch,version"]).ok()
    } else {
        None
    };
    if let Some(with_ver) = &with_ver {
        for l in with_ver.lines() {
            let c: Vec<&str> = l.split('\t').map(str::trim).collect();
            if let [id, branch, ver, ..] = &c[..] {
                if let Some(slot) = latest.get_mut(&(*id, *branch)) {
                    *slot = (*ver).to_string();
                }
            }
        }
    }
    let mut apps: HashSet<&str> = HashSet::new();
    for [id, name, version, origin, branch] in parsed_apps {
        apps.insert(id);
        if claimed.contains(id) || ignore.contains(&id.to_lowercase()) || ignore.contains(&name.to_lowercase()) {
            continue;
        }
        let mut row = Row::new(name, kind.clone());
        row.icon = crate::icons::flatpak(id, label == "user");
        row.installed = Some(version.to_string()).filter(|v| !v.is_empty());
        row.remove = Some(Removal::Flatpak { id: id.to_string(), branch: Some(branch.to_string()).filter(|b| !b.is_empty()), user: label == "user" });
        if !live.contains(origin) {
            row.status = Status::NoSource;
            row.note = Some(format!(
                "{id} came from a .flatpak file or a removed remote ({origin}), so nothing updates it. Add it to sources.toml."
            ));
        } else if let Some(new) = latest.get(&(id, branch)) {
            row.status = Status::Update;
            row.latest = Some(if new.is_empty() { "newer build".into() } else { new.clone() });
            row.fix = Some(format!("flatpak update {scope} -y {id}//{branch}"));
            row.news = (origin == "flathub").then(|| format!("https://flathub.org/apps/{id}"));
        } else {
            row.status = Status::UpToDate;
            row.latest = row.installed.clone();
        }
        out.rows.push(row);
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
    out.rows.push(row);
    out
}

/// "a, b, c and 4 more".
fn list_some<S: AsRef<str>>(items: &[S]) -> String {
    let shown: Vec<&str> = items.iter().take(8).map(AsRef::as_ref).collect();
    let more = if items.len() > 8 { format!(" and {} more", items.len() - 8) } else { String::new() };
    format!("{}{more}", shown.join(", "))
}

/// What a pending (staged or finalized-for-next-boot) rpm-ostree deployment changes.
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct StagedState {
    /// A new deployment is waiting for a restart.
    pub pending: bool,
    /// RPM package names already updated or switched to a repo in the pending deployment.
    /// Only used when `staged_versions` couldn't be read.
    pub staged_rpms: HashSet<String>,
    /// Exact "version-release" of each package the pending deployment adds or changes
    /// (from `rpm-ostree db diff`). `None` if the diff couldn't be read.
    pub staged_versions: Option<HashMap<String, String>>,
    /// Packages layered from a repo in the deployment the next rpm-ostree command starts from (the
    /// pending one, else the running one): `rpm-ostree upgrade` updates them.
    pub repo_rpms: HashSet<String>,
    /// Every package layered in that deployment, from a repo or a file: what can be uninstalled.
    pub layered: HashSet<String>,
    /// Packages the running system still has and the pending deployment doesn't.
    pub removed: HashSet<String>,
}

/// Package versions the pending deployment adds, upgrades or downgrades, from `rpm-ostree db diff`:
/// "  example-editor 26.1201.41126-1 -> 26.1204.51411-1" under Upgraded/Downgraded, a NEVRA under Added.
fn parse_db_diff(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut section = "";
    for line in text.lines() {
        if !line.starts_with(' ') {
            section = line.trim().trim_end_matches(':');
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        match (section, words.as_slice()) {
            ("Upgraded" | "Downgraded", [name, _, "->", new]) => {
                out.insert(name.to_string(), new.to_string());
            }
            ("Added", [nevra]) => {
                if let Some(name) = nevra_name(nevra) {
                    let vr = &nevra[name.len() + 1..];
                    let vr = vr.rsplit_once('.').map_or(vr, |(vr, _arch)| vr);
                    out.insert(name.to_string(), vr.to_string());
                }
            }
            _ => {}
        }
    }
    out
}

/// Extract the RPM package name from a NEVRA like "example-editor-26.1201.41126-1.x86_64"
/// or "example-terminal-v0.2026.12.02.08.21.stable_02-1.x86_64".
fn nevra_name(nevra: &str) -> Option<&str> {
    let (nv, _rel) = nevra.rsplit_once('-')?;
    let (name, _ver) = nv.rsplit_once('-')?;
    (!name.is_empty()).then_some(name)
}

fn str_list<'a>(d: &'a serde_json::Value, key: &str) -> Vec<&'a str> {
    d[key].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default()
}

/// Compare the booted and pending deployments to see which layered RPMs are already staged.
fn staged_state_from(booted: Option<&serde_json::Value>, staged: Option<&serde_json::Value>) -> StagedState {
    let repo_rpms: HashSet<String> =
        staged.or(booted).map(|d| str_list(d, "requested-packages").into_iter().map(str::to_string).collect()).unwrap_or_default();
    let names = |d: &serde_json::Value| -> HashSet<String> {
        let files = str_list(d, "requested-local-packages").into_iter().filter_map(nevra_name);
        str_list(d, "requested-packages").into_iter().chain(files).map(str::to_string).collect()
    };
    let layered = staged.or(booted).map(names).unwrap_or_default();
    let Some(staged) = staged else {
        return StagedState { repo_rpms, layered, ..Default::default() };
    };
    let mut staged_rpms = HashSet::new();
    let staged_req: HashSet<&str> = str_list(staged, "requested-packages").into_iter().collect();
    let staged_local: Vec<&str> = str_list(staged, "requested-local-packages");
    if let Some(booted) = booted {
        let booted_req: HashSet<&str> = str_list(booted, "requested-packages").into_iter().collect();
        let booted_local: HashSet<&str> = str_list(booted, "requested-local-packages").into_iter().collect();
        let image_changed = staged["container-image-reference-digest"].as_str() != booted["container-image-reference-digest"].as_str()
            || staged["base-checksum"].as_str() != booted["base-checksum"].as_str();
        // Repo-layered packages newly added/switched from a local RPM, or upgraded alongside a new base image.
        for pkg in &staged_req {
            if !booted_req.contains(pkg) || image_changed {
                staged_rpms.insert((*pkg).to_string());
            }
        }
        // Local RPM files newly installed or replaced with a different NEVRA.
        for nevra in &staged_local {
            if !booted_local.contains(nevra) {
                if let Some(name) = nevra_name(nevra) {
                    staged_rpms.insert(name.to_string());
                }
            }
        }
    } else {
        for pkg in staged_req {
            staged_rpms.insert(pkg.to_string());
        }
        for nevra in staged_local {
            if let Some(name) = nevra_name(nevra) {
                staged_rpms.insert(name.to_string());
            }
        }
    }
    let removed = booted.map(names).unwrap_or_default().difference(&layered).cloned().collect();
    StagedState { pending: true, staged_rpms, repo_rpms, layered, removed, ..Default::default() }
}

/// The booted rpm-ostree / bootc system image (Bazzite, Silverblue, Kinoite...),
/// plus what a pending deployment already has staged for the next restart,
/// from one `rpm-ostree status`.
pub fn rpm_ostree_with_pending() -> (Vec<Row>, StagedState) {
    if !have("rpm-ostree") || !Path::new("/run/ostree-booted").exists() {
        return (vec![], StagedState::default());
    }
    let os_name = crate::icons::os_release()
        .lines()
        .find_map(|l| l.strip_prefix("NAME="))
        .map(|n| n.trim_matches('"').to_string())
        .unwrap_or_else(|| "System".into());
    let name = format!("{os_name} system image");
    let status = match ostree_status() {
        Ok(v) => v,
        Err(e) => return (vec![Row::error(name, "system", e)], StagedState::default()),
    };
    let deployments = status["deployments"].as_array().cloned().unwrap_or_default();
    let staged = pending(&deployments);
    let booted = deployments.iter().find(|d| d["booted"] == true).cloned();
    let state = full_state(booted.as_ref(), staged.as_ref());
    let Some(booted) = booted else {
        return (vec![Row::error(name, "system", "rpm-ostree reports no booted deployment")], state);
    };
    (vec![ostree_row(name, &booted, staged.as_ref())], state)
}

fn ostree_status() -> Result<serde_json::Value, String> {
    run(30, "rpm-ostree", &["status", "--json"])
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).map_err(|e| format!("rpm-ostree status: {e}")))
}

fn ostree_row(name: String, booted: &serde_json::Value, staged: Option<&serde_json::Value>) -> Row {
    let version = |d: &serde_json::Value| d["version"].as_str().map(str::to_string);
    // Only the system image: Bazzite's `ujust update` also updates Flatpaks, Homebrew and containers,
    // which have their own rows.
    let fix = "rpm-ostree upgrade";

    // Image-based systems (Bazzite, Bluefin...): `rpm-ostree upgrade --check` misses new
    // images, so ask the registry directly and compare digests.
    if let Some(image) = booted["container-image-reference"].as_str().and_then(registry_image) {
        match booted["container-image-reference-digest"].as_str().filter(|d| !d.is_empty()) {
            Some(digest) => {
                let staged = staged.map(|s| Image {
                    // A pending deployment without a digest (packages only) keeps the booted image.
                    digest: s["container-image-reference-digest"].as_str().unwrap_or(digest).to_string(),
                    version: version(s),
                });
                let booted = Image { digest: digest.to_string(), version: version(booted) };
                if let Some(row) = image_check(&name, image, &booted, staged.as_ref(), fix) {
                    return row;
                }
            }
            // Without the running image's digest there is nothing to compare. skopeo used to be
            // the only way to compare, so with it this stays an error; without it, ask rpm-ostree.
            None if have("skopeo") => return Row::error(name, "system", "rpm-ostree doesn't list the running image's digest"),
            None => {}
        }
    }

    let out = match run_raw(180, "rpm-ostree", &["upgrade", "--check"]) {
        Ok(o) => o,
        Err(e) => return Row::error(name, "system", e),
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut row = Row::new(name, "system");
    row.installed = version(booted);
    // rpm-ostree exits 77 when there is nothing new.
    if out.status.code() == Some(77) || text.contains("No updates available") {
        row.status = Status::UpToDate;
        row.latest = row.installed.clone();
        if let Some(s) = staged {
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
        return Row::error(row.name, "system", err.trim().lines().last().unwrap_or("check failed").to_string());
    }
    row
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

/// What a pending system deployment has staged for the next restart (without running the
/// registry check `rpm_ostree_with_pending` also runs).
pub fn staged_state() -> StagedState {
    if !Path::new("/run/ostree-booted").exists() {
        return StagedState::default();
    }
    let Ok(v) = ostree_status() else {
        return StagedState::default();
    };
    let Some(deployments) = v["deployments"].as_array() else {
        return StagedState::default();
    };
    let staged = pending(deployments);
    let booted = deployments.iter().find(|d| d["booted"] == true);
    full_state(booted, staged.as_ref())
}

/// `staged_state_from`, plus the exact versions waiting for the next boot.
fn full_state(booted: Option<&serde_json::Value>, staged: Option<&serde_json::Value>) -> StagedState {
    let mut state = staged_state_from(booted, staged);
    if state.pending {
        state.staged_versions = run(30, "rpm-ostree", &["db", "diff"]).ok().map(|t| parse_db_diff(&t));
    }
    state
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

/// Compare the registry's image with the running (and staged) one. Asks the registry over
/// HTTP first, then `skopeo`. `None` when neither can be used, so the caller asks rpm-ostree.
fn image_check(name: &str, image: &str, booted: &Image, staged: Option<&Image>, fix: &str) -> Option<Row> {
    // An image already on this machine needs no version label: the booted row has its version,
    // and a staged one only when rpm-ostree knows the staged version.
    let mut skip = vec![booted.digest.as_str()];
    if let Some(s) = staged.filter(|s| s.version.is_some()) {
        skip.push(s.digest.as_str());
    }
    let (remote_digest, remote_version) = match upstream::oci_inspect(image, &skip) {
        Ok(oci) => (oci.digest, oci.version),
        Err(_) if have("skopeo") => match skopeo_inspect(image) {
            Ok(found) => found,
            Err(e) => return Some(Row::error(name, "system", e)),
        },
        Err(_) => return None,
    };
    let mut row = Row::new(name, "system");
    row.installed = booted.version.clone();
    image_status(&mut row, &remote_digest, remote_version, booted, staged, fix);
    Some(row)
}

/// The registry's digest and version label for an image, from `skopeo`.
fn skopeo_inspect(image: &str) -> Result<(String, Option<String>), String> {
    let url = format!("docker://{image}");
    let json = run(90, "skopeo", &["inspect", "--no-tags", &url])?;
    let v: serde_json::Value = serde_json::from_str(&json).map_err(|e| format!("skopeo printed bad JSON: {e}"))?;
    let digest = v["Digest"].as_str().filter(|d| !d.is_empty()).ok_or_else(|| format!("the registry gave no digest for {image}"))?;
    let version = v["Labels"]["org.opencontainers.image.version"].as_str().map(str::to_string);
    Ok((digest.to_string(), version))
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

/// Pending package updates inside Distrobox containers: the running ones, or with `stopped`
/// every one (which starts them).
pub fn distrobox(stopped: bool) -> Vec<Row> {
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
        .filter_map(|l| {
            let mut cols = l.split('|').skip(1).map(str::trim);
            let (name, status) = (cols.next()?, cols.next().unwrap_or_default());
            (!name.is_empty() && (stopped || status.starts_with("Up"))).then(|| name.to_string())
        })
        .collect();
    std::thread::scope(|s| {
        let handles: Vec<_> = boxes.iter().map(|b| (b, s.spawn(move || distrobox_one(b)))).collect();
        handles
            .into_iter()
            .map(|(b, h)| h.join().unwrap_or_else(|_| Row::error(format!("{b} (container)"), "distrobox", "check crashed")))
            .collect()
    })
}

/// Only reads package lists, over https: a repo whose list is signed with a key not yet accepted
/// would otherwise stop to ask and be skipped. Installing still checks every package's signature.
/// Prints a marker naming the package manager, so start-up chatter before it is ignored.
const BOX_SCRIPT: &str = "\
if command -v dnf >/dev/null 2>&1; then echo '@@housekeeper dnf'; dnf -q check-update --setopt=metadata_expire=3600 '--setopt=*.repo_gpgcheck=0' </dev/null; s=$?; [ $s -eq 100 ] && s=0; exit $s; \
elif command -v apt >/dev/null 2>&1; then sudo -n apt-get update -qq --error-on=any >/dev/null 2>&1 || stale=1; echo '@@housekeeper apt'; \
[ -n \"$stale\" ] && echo '@@stale'; apt list --upgradable 2>/dev/null; \
elif command -v checkupdates >/dev/null 2>&1; then echo '@@housekeeper pacman'; checkupdates; s=$?; [ $s -eq 2 ] && s=0; exit $s; \
elif command -v pacman >/dev/null 2>&1; then echo '@@housekeeper pacman'; echo '@@stale'; pacman -Qu; s=$?; [ $s -eq 1 ] && s=0; exit $s; \
else echo '@@housekeeper none'; fi";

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
    if text.lines().any(|l| l.trim() == "@@housekeeper pacman") {
        "Arch needs pacman-contrib (for checkupdates) in this container to see new updates"
    } else {
        "couldn't refresh the package lists (a mirror is down, or sudo needs a password), so updates may be waiting"
    }
}

/// Package names from the script's output, by package manager.
fn box_packages(text: &str) -> Result<Vec<String>, String> {
    let mut lines = text.lines().skip_while(|l| !l.starts_with("@@housekeeper "));
    let manager = lines.next().and_then(|l| l.strip_prefix("@@housekeeper ")).ok_or("container gave no answer")?.trim();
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

/// AppImages in the scanned folders, and those in `linked`, that the config doesn't already track.
pub fn appimages(dirs: &[PathBuf], linked: Vec<PathBuf>, claimed: &HashSet<PathBuf>, ignore: &HashSet<String>) -> Vec<Row> {
    let mut seen = HashSet::new();
    let files: Vec<PathBuf> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .chain(linked)
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("appimage")))
        .filter(|p| {
            let real = p.canonicalize().unwrap_or_else(|_| p.clone());
            !claimed.contains(&real) && seen.insert(real)
        })
        .collect();
    if files.is_empty() {
        return vec![];
    }
    if !have("7z") {
        return vec![Row::error("AppImages", "appimage", "7z isn't installed, so Housekeeper can't look inside AppImages")];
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
    row.remove = Some(Removal::AppImage { path: path.to_path_buf() });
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
    let mut row = Row::new(name, kind);
    row.news = Some(page);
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
        // `housekeeper get <file>` downloads the release's AppImage over this one.
        row.fix(get_fix(path))
    } else {
        row
    }
}

/// The command that installs the newest release over this AppImage.
fn get_fix(path: &Path) -> String {
    format!("housekeeper get {}", crate::util::shell_quote(&path.to_string_lossy()))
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
    fn knows_what_can_be_uninstalled_and_what_already_was() {
        let d = |repo: &[&str], files: &[&str]| serde_json::json!({"requested-packages": repo, "requested-local-packages": files});
        let set = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<HashSet<String>>();
        let now = d(&["example-terminal", "gtk3-devel"], &["example-player-0.21.3-1.x86_64"]);
        let s = staged_state_from(Some(&now), None);
        assert_eq!((s.layered, s.removed), (set(&["example-terminal", "gtk3-devel", "example-player"]), set(&[])));
        // The terminal was uninstalled; the player moved from a file to its repo, so it stays.
        let s = staged_state_from(Some(&now), Some(&d(&["gtk3-devel", "example-player"], &[])));
        assert_eq!((s.layered, s.removed), (set(&["gtk3-devel", "example-player"]), set(&["example-terminal"])));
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
        let dnf = "Starting container...\n@@housekeeper dnf\n\nvim-enhanced.x86_64   2:9.1-1.fc45   updates\npython3.12.x86_64  3.12.8-1  updates\nObsoleting packages\nold.x86_64 1 updates\n";
        assert_eq!(box_packages(dnf).unwrap(), vec!["python3.12", "vim-enhanced"]);
        let apt = "@@housekeeper apt\nListing...\nlibc6/stable 2.36-9 amd64 [upgradable from: 2.36-8]\n";
        assert_eq!(box_packages(apt).unwrap(), vec!["libc6"]);
        let pacman = "@@housekeeper pacman\nlinux 6.1-1 -> 6.2-1\npython3.12 1 -> 2\n";
        assert_eq!(box_packages(pacman).unwrap(), vec!["linux", "python3.12"]);
        assert!(box_packages("@@housekeeper dnf\n").unwrap().is_empty());
        assert!(box_packages("@@housekeeper none\n").is_err());
        assert!(box_packages("Error: container failed\n").is_err());
    }

    #[test]
    fn reads_staged_versions() {
        let diff = "ostree diff commit from: booted deployment (cb9b)\nostree diff commit to:   pending deployment (625a)\n\
                    Upgraded:\n  example-editor 26.1201.41126-1 -> 26.1204.51411-1\nAdded:\n  xkill-1.0.6-5.fc45.x86_64\nRemoved:\n  snapd-2.6-1.fc45.x86_64\n";
        let v = parse_db_diff(diff);
        assert_eq!(v.get("example-editor").map(String::as_str), Some("26.1204.51411-1"));
        assert_eq!(v.get("xkill").map(String::as_str), Some("1.0.6-5.fc45"));
        assert!(!v.contains_key("snapd"), "a removed package isn't installed");
    }

    #[test]
    fn detects_staged_rpms() {
        assert_eq!(nevra_name("example-editor-26.1201.41126-1.x86_64"), Some("example-editor"));
        assert_eq!(nevra_name("example-terminal-v0.2026.12.02.08.21.stable_02-1.x86_64"), Some("example-terminal"));
        assert_eq!(nevra_name("plain"), None);

        let booted = serde_json::json!({
            "booted": true,
            "container-image-reference-digest": "sha256:old",
            "requested-packages": ["snapd", "xkill"],
            "requested-local-packages": [
                "example-editor-26.1201.41126-1.x86_64",
                "example-terminal-v0.2026.12.02.08.21.stable_02-1.x86_64"
            ]
        });
        let staged = serde_json::json!({
            "staged": true,
            "container-image-reference-digest": "sha256:new",
            "requested-packages": ["example-editor", "snapd", "xkill"],
            "requested-local-packages": [
                "example-terminal-v0.2026.12.02.08.21.stable_02-1.x86_64"
            ]
        });
        let st = staged_state_from(Some(&booted), Some(&staged));
        assert!(st.pending);
        assert!(st.staged_rpms.contains("example-editor"), "switched from local to repo");
        assert!(st.repo_rpms.contains("example-editor"), "the next command starts from the pending deployment");
        assert!(!staged_state_from(Some(&booted), None).repo_rpms.contains("example-editor"), "still a local file");
        assert!(!st.staged_rpms.contains("example-terminal"), "unchanged local RPM is not staged");

        // Local RPM replaced with a newer version file.
        let staged_terminal = serde_json::json!({
            "staged": true,
            "container-image-reference-digest": "sha256:old",
            "requested-packages": ["snapd", "xkill"],
            "requested-local-packages": [
                "example-editor-26.1201.41126-1.x86_64",
                "example-terminal-v0.2026.12.09.08.21.stable_01-1.x86_64"
            ]
        });
        let st2 = staged_state_from(Some(&booted), Some(&staged_terminal));
        assert!(st2.staged_rpms.contains("example-terminal"));
        assert!(!st2.staged_rpms.contains("example-editor"));
        assert!(!st2.staged_rpms.contains("snapd"), "unchanged repo pkg on package-only staging");
    }
}
