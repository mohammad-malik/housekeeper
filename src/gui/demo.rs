//! Fake data for `UPCHECK_GUI_DEMO`, used to review the window's states. Runs nothing.

use super::logic::{Job, LogKind, Tracked};
use crate::model::{Row, Status};
use std::collections::HashMap;

pub fn rows() -> Vec<Row> {
    let mut rows = vec![
        Row::new("Bazzite system image", "system").versions("45.20261205", "45.20261207", false).fix("rpm-ostree upgrade"),
        Row::new("DemoMusic", "flatpak file").versions("0.17.3", "0.18.0", false).fix("upcheck get demomusic"),
        Row::new("Firefox", "flatpak user").versions("146.0", "146.0.1", false).fix("flatpak update --user -y org.mozilla.firefox"),
        Row::new("Broken Example", "appimage").versions("1.0.0", "1.1.0", false).fix("upcheck get broken-example"),
        Row::new("ARatherLongApplicationNameThatKeepsGoing", "app")
            .versions("2026.12.07.1821-8ccc24e8", "2026.12.08.1245-89e405e2b", true)
            .fix("upcheck get long-name"),
        Row::new("T3 Code (Beta)", "appimage, may self-update")
            .versions("0.1.14", "0.1.15", false)
            .fix("Open the app. If it doesn't, download: https://example.com/t3."),
        Row::new("DemoChat", "flatpak file").fix("upcheck get demochat"),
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
            .fix("When you are sure, run `fwupdmgr update` in a terminal."),
    );
    rows[6].latest = Some("0.21.3".into());
    rows[6].status = Status::NotInstalled;
    rows[7].latest = Some("3.2.0".into());
    rows[8].installed = Some("1.4.2".into());
    rows[8].status = Status::NoSource;
    for (i, (n, k)) in [("Steam", "flatpak system"), ("Discord", "flatpak user"), ("OBS Studio", "flatpak system"), ("btop", "brew"), ("GIMP", "flatpak user"), ("Bottles", "flatpak user")]
        .iter()
        .enumerate()
    {
        let v = format!("{}.{}.0", i + 1, i * 3);
        rows.push(Row::new(*n, *k).versions(&v, &v, false));
    }
    if std::env::var("UPCHECK_GUI_DEMO").as_deref() == Ok("clean") {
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

/// `[[app]]` entries to go with the fake rows.
pub fn tracked() -> Vec<Tracked> {
    let t = |name: &str, kind: &str| Tracked { name: name.into(), kind: kind.into(), flatpak: None, icon: None };
    vec![t("DemoMusic", "flatpak file"), t("DemoChat", "flatpak file"), t("Broken Example", "appimage"), t("Hand-installed CLI", "app")]
}

/// A fake background job: sleeps, then succeeds unless the name says "Broken".
pub fn job(name: &str) -> (bool, String) {
    std::thread::sleep(std::time::Duration::from_secs(3));
    if name.contains("Broken") {
        (false, "Downloading broken-example-1.1.0.AppImage\ncurl: (22) The requested URL returned error: 404".into())
    } else {
        (true, format!("Installed the new version of {name}."))
    }
}

/// Show every job state at once, for screenshots.
pub fn preset(jobs: &mut HashMap<String, Job>, log: &mut Vec<(LogKind, String, String)>, batch: &mut (usize, usize)) {
    jobs.insert("Bazzite system image".into(), Job::Launched);
    jobs.insert("DemoMusic".into(), Job::Running);
    jobs.insert("ARatherLongApplicationNameThatKeepsGoing".into(), Job::Queued);
    jobs.insert("Firefox".into(), Job::Done);
    *batch = (2, 4);
    log.push((LogKind::Done, "07:42".into(), "Firefox updated".into()));
    log.push((LogKind::Output, String::new(), "Installed the new version of Firefox.".into()));
    let log_at = log.len();
    jobs.insert("Broken Example".into(), Job::Failed { reason: super::logic::failure_reason("curl: (22) The requested URL returned error: 404"), log_at });
    log.push((LogKind::Failed, "07:42".into(), "Broken Example failed to update".into()));
    log.push((LogKind::Output, String::new(), "Downloading broken-example-1.1.0.AppImage".into()));
    log.push((LogKind::Output, String::new(), "curl: (22) The requested URL returned error: 404".into()));
}
