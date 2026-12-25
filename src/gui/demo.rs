//! Fake data for `HOUSEKEEPER_GUI_DEMO`, used to review the window's states. Runs nothing.

use super::logic::{Job, LogKind, Tracked};
use crate::model::{Row, Status};
use std::collections::HashMap;

pub fn rows() -> Vec<Row> {
    let mut rows = vec![
        Row::new("Bazzite system image", "system").versions("45.20261205", "45.20261207", false).fix("rpm-ostree upgrade"),
        Row::new("Shell extras", "system").versions("1.4", "1.5", false).fix("ujust update-extras"),
        Row::new("DemoMusic", "flatpak file").versions("0.17.3", "0.18.0", false).fix("housekeeper get demomusic"),
        Row::new("Firefox", "flatpak user").versions("146.0", "146.0.1", false).fix("flatpak update --user -y org.mozilla.firefox"),
        Row::new("Broken Example", "appimage").versions("1.0.0", "1.1.0", false).fix("housekeeper get broken-example"),
        Row::new("ARatherLongApplicationNameThatKeepsGoing", "app")
            .versions("2026.12.07.1821-8ccc24e8", "2026.12.08.1245-89e405e2b", true)
            .fix("housekeeper get long-name"),
        Row::new("T3 Code (Beta)", "appimage, may self-update")
            .versions("0.1.14", "0.1.15", false)
            .fix("Open the app. If it doesn't, download: https://example.com/t3."),
        Row::new("DemoChat", "flatpak file").fix("housekeeper get demochat"),
        Row::new("Mystery Tool", "appimage").note("Couldn't read the installed version from the file name."),
        Row::new("Hand-installed CLI", "app").note("Nothing to compare against yet."),
        Row::error("Some Repo App", "rpm", "repo.example.com: request timed out after 15 s"),
    ];
    rows.push(Row::new("Warp", "rpm").versions("0.2026.12.02.08.21.stable_02-1", "0.2026.12.16.08.18.stable_00-1", false).fix("Restart the computer to finish installing 0.2026.12.16.08.18.stable_00-1. It is already staged for the next boot."));
    rows.push(Row::new("Chat Nightly", "app").versions("2.0.101652", "2.0.102043", false).note("Discord has a newer build, but DemoStore hasn't approved it yet."));
    rows.push(
        Row::new("UEFI dbx", "firmware")
            .versions("20160809", "20260707", false)
            .note("Secure Boot's list of blocked boot loaders. It can stop a custom boot loader from starting.")
            .fix("When you are sure, run `fwupdmgr update 362301da643102b9f38477387e2193e57abaa590` in a terminal."),
    );
    for r in &mut rows {
        if matches!(r.name.as_str(), "DemoMusic" | "Firefox" | "Warp") {
            r.news = Some("https://example.com/releases".into());
        }
    }
    rows[7].latest = Some("0.21.3".into());
    rows[7].status = Status::NotInstalled;
    rows[8].latest = Some("3.2.0".into());
    rows[9].installed = Some("1.4.2".into());
    rows[9].status = Status::NoSource;
    for (i, (n, k)) in [("Steam", "flatpak system"), ("Discord", "flatpak user"), ("OBS Studio", "flatpak system"), ("btop", "brew"), ("GIMP", "flatpak user"), ("Bottles", "flatpak user")]
        .iter()
        .enumerate()
    {
        let v = format!("{}.{}.0", i + 1, i * 3);
        rows.push(Row::new(*n, *k).versions(&v, &v, false));
    }
    add_removals(&mut rows);
    if std::env::var("HOUSEKEEPER_GUI_DEMO").as_deref() == Ok("clean") {
        rows.retain(|r| r.status == Status::UpToDate);
    }
    // Real icons where this computer has an app by that name; letters for the made-up ones.
    for r in &mut rows {
        r.icon = crate::icons::by_name(&r.name).or_else(|| crate::icons::generic(&r.kind));
    }
    super::sort_rows(&mut rows);
    crate::category::fill(&mut rows);
    rows
}

/// Give the fake apps something to uninstall.
fn add_removals(rows: &mut [Row]) {
    use crate::remove::Removal;
    for r in rows {
        let id = |user| Some(Removal::Flatpak { id: format!("org.example.{}", r.name.replace(' ', "")), branch: Some("stable".into()), user });
        r.remove = match r.kind.as_str() {
            "flatpak system" => id(false),
            "flatpak user" | "flatpak file" if r.status != Status::NotInstalled => id(true),
            "appimage" => Some(Removal::AppImage { path: crate::util::home().join(format!("Applications/{}.AppImage", r.name.replace(' ', ""))) }),
            "rpm" if r.status == Status::Update => Some(Removal::Rpm { package: r.name.to_lowercase() }),
            _ => None,
        };
    }
}

/// A tidy list of well-known apps, for the README's screenshots.
pub fn showcase() -> Vec<Row> {
    let new = |name: &str, kind: &str, from: &str, to: &str, fix: &str| Row::new(name, kind).versions(from, to, false).fix(fix);
    let mut rows = vec![
        new("Bazzite system image", "system", "45.20261214", "45.20261221", "rpm-ostree upgrade"),
        new("Firefox", "flatpak system", "146.0", "146.0.1", "flatpak update --system -y org.mozilla.firefox//stable"),
        new("OBS Studio", "flatpak system", "32.0.2", "32.0.4", "flatpak update --system -y com.obsproject.Studio//stable"),
        new("LocalSend", "appimage", "1.17.0", "1.18.0", "housekeeper get localsend"),
        new("VLC", "flatpak system", "3.0.21", "3.0.22", "flatpak update --system -y org.videolan.VLC//stable"),
        new("UEFI dbx", "firmware", "20250902", "20260707", "When you are sure, run `fwupdmgr update` in a terminal.")
            .note("Secure Boot's list of blocked boot loaders. It can stop a custom boot loader from starting."),
    ];
    let fine = [
        ("Bitwarden", "flatpak system", "2026.11.1"),
        ("Filelight", "flatpak system", "26.08.3"),
        ("Flatseal", "flatpak system", "2.4.0"),
        ("Gwenview", "flatpak system", "26.08.3"),
        ("Heroic", "flatpak system", "2.19.0"),
        ("KCalc", "flatpak system", "26.08.3"),
        ("Okular", "flatpak system", "26.08.3"),
        ("Rust", "rustup", "1.92.0"),
        ("Steam", "rpm", "1.0.0.85"),
        ("Zed", "flatpak system", "0.217.3"),
    ];
    rows.extend(fine.map(|(n, k, v)| Row::new(n, k).versions(v, v, false)));
    let news = "https://example.com/releases";
    for r in rows.iter_mut().filter(|r| r.status == Status::Update && r.kind != "firmware") {
        r.news = Some(news.into());
    }
    add_removals(&mut rows);
    for r in &mut rows {
        // VLC has several menu entries by that name.
        let vlc = (r.name == "VLC").then(|| crate::icons::flatpak("org.videolan.VLC", false)).flatten();
        r.icon = vlc.or_else(|| crate::icons::by_name(&r.name)).or_else(|| crate::icons::generic(&r.kind));
    }
    super::sort_rows(&mut rows);
    crate::category::fill(&mut rows);
    rows
}

/// `[[app]]` entries to go with the fake rows.
pub fn tracked() -> Vec<Tracked> {
    let t = |name: &str, kind: &str| Tracked { name: name.into(), kind: kind.into(), flatpak: None, icon: None };
    vec![t("DemoMusic", "flatpak file"), t("DemoChat", "flatpak file"), t("Broken Example", "appimage"), t("Hand-installed CLI", "app")]
}

/// A fake background job: sleeps, then succeeds unless the name says "Broken".
pub fn job(name: &str) -> (bool, String) {
    std::thread::sleep(std::time::Duration::from_secs(if cfg!(test) { 600 } else { 3 }));
    if name.contains("Broken") {
        (false, "Downloading broken-example-1.1.0.AppImage\ncurl: (22) The requested URL returned error: 404".into())
    } else {
        (true, format!("Installed the new version of {name}."))
    }
}

/// Show every job state at once, for screenshots.
pub fn preset(jobs: &mut HashMap<String, Job>, log: &mut Vec<(LogKind, String, String)>) {
    jobs.insert("Shell extras".into(), Job::Launched);
    jobs.insert("DemoMusic".into(), Job::Running);
    jobs.insert("ARatherLongApplicationNameThatKeepsGoing".into(), Job::Queued);
    jobs.insert("Firefox".into(), Job::Done);
    let today = super::logic::today();
    log.push((LogKind::Done, format!("{} 21:15", super::logic::days_ago(1)), "DemoMusic updated from 0.17.2 to 0.17.3".into()));
    log.push((LogKind::Done, format!("{today} 07:42"), "Firefox updated from 146.0 to 146.0.1".into()));
    let log_at = log.len();
    jobs.insert("Broken Example".into(), Job::Failed { reason: super::logic::failure_reason("curl: (22) The requested URL returned error: 404"), log_at });
    log.push((LogKind::Failed, format!("{today} 07:42"), "Broken Example failed to update from 1.0.0 to 1.1.0".into()));
    log.push((LogKind::Output, String::new(), "Downloading broken-example-1.1.0.AppImage".into()));
    log.push((LogKind::Output, String::new(), "curl: (22) The requested URL returned error: 404".into()));
}
