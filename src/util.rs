//! Small helpers: running programs, downloading, paths and version comparison.

use std::cmp::Ordering;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into()))
}

/// Expand a leading `~/` to the home folder.
pub fn expand(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => home().join(rest),
        None if p == "~" => home(),
        None => PathBuf::from(p),
    }
}

/// An XDG base folder such as `XDG_STATE_HOME`, ignoring empty or relative values as the spec says.
pub fn xdg_dir(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| expand(fallback))
}

/// Is a program available on PATH?
pub fn have(prog: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|d| d.join(prog).is_file()))
        .unwrap_or(false)
}

/// A command under `timeout`, with untranslated output so it can be parsed.
/// `-k 5` kills it outright if it ignores the first signal.
fn timed(secs: u32, prog: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new("timeout");
    cmd.args(["-k", "5", &secs.to_string(), prog])
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .env_remove("LANGUAGE")
        // `brew outdated` would otherwise run `brew update` first, changing Homebrew itself.
        .env("HOMEBREW_NO_AUTO_UPDATE", "1");
    cmd
}

fn timed_out(prog: &str, secs: u32, out: &Output) -> Option<String> {
    // 124: timed out; 137: killed after ignoring the first signal.
    matches!(out.status.code(), Some(124 | 137)).then(|| format!("{prog} took longer than {secs}s"))
}

/// Run a program under `timeout`, returning its raw output whatever the exit code.
pub fn run_raw(secs: u32, prog: &str, args: &[&str]) -> Result<Output, String> {
    let out = timed(secs, prog, args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not start {prog}: {e}"))?;
    match timed_out(prog, secs, &out) {
        Some(e) => Err(e),
        // `timeout` exits 126 or 127 when it can't run the program at all.
        None if matches!(out.status.code(), Some(126 | 127)) && out.stdout.is_empty() => {
            Err(format!("could not start {prog}: {}", String::from_utf8_lossy(&out.stderr).trim()))
        }
        None => Ok(out),
    }
}

fn failure(prog: &str, out: &Output) -> String {
    let err = String::from_utf8_lossy(&out.stderr);
    let last = err.trim().lines().last().unwrap_or("").trim();
    if last.is_empty() {
        format!("{prog} failed ({})", out.status)
    } else {
        format!("{prog}: {last}")
    }
}

/// Run a program and return stdout as bytes, failing on a non-zero exit.
pub fn run_bytes(secs: u32, prog: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = run_raw(secs, prog, args)?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(failure(prog, &out))
    }
}

/// Run a program and return stdout as text, failing on a non-zero exit.
pub fn run(secs: u32, prog: &str, args: &[&str]) -> Result<String, String> {
    run_bytes(secs, prog, args).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Feed `input` to a program's stdin under `timeout` and return its stdout.
pub fn run_input(secs: u32, prog: &str, args: &[&str], input: Vec<u8>) -> Result<Vec<u8>, String> {
    let mut child = timed(secs, prog, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start {prog}: {e}"))?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let _ = writer.join();
    if let Some(e) = timed_out(prog, secs, &out) {
        return Err(e);
    }
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(failure(prog, &out))
    }
}

/// Decompress with gzip / zstd / xz / bzip2 (`-dc`).
pub fn pipe(prog: &str, input: Vec<u8>) -> Result<Vec<u8>, String> {
    run_input(60, prog, &["-dc"], input)
}

const UA: &str = "upcheck/0.1 (update checker)";

/// curl config read from stdin, so a GitHub token never shows up in the process list.
fn curl_config(url: &str) -> Vec<u8> {
    match std::env::var("GITHUB_TOKEN") {
        Ok(token) if url.starts_with("https://api.github.com/") && !token.trim().is_empty() => {
            format!("header = \"Authorization: Bearer {}\"\n", token.trim()).into_bytes()
        }
        _ => vec![],
    }
}

/// Download a URL into memory with curl.
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let args = [
        "-fsSL", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "15", "--max-time", "45", "-A", UA,
        "-K", "-", url,
    ];
    run_input(50, "curl", &args, curl_config(url)).map_err(|e| {
        if url.starts_with("https://api.github.com/") && (e.contains("403") || e.contains("429")) {
            "GitHub's API hourly limit was hit. Wait an hour, or set GITHUB_TOKEN.".to_string()
        } else if url.starts_with("https://api.github.com/") && e.contains("401") {
            "GitHub's API refused GITHUB_TOKEN (expired or wrong?).".to_string()
        } else {
            format!("download failed: {url} ({e})")
        }
    })
}

pub fn fetch_json(url: &str) -> Result<serde_json::Value, String> {
    let body = fetch(url)?;
    serde_json::from_slice(&body).map_err(|e| format!("bad JSON from {url}: {e}"))
}

/// The URL a page ends up at after following its redirects (HEAD requests only).
pub fn final_url(url: &str) -> Result<String, String> {
    let args = [
        "-fsSIL", "--max-redirs", "5", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "15",
        "--max-time", "20", "-A", UA, "-o", "/dev/null", "-w", "%{url_effective}", url,
    ];
    run(25, "curl", &args).map(|s| s.trim().to_string()).map_err(|e| format!("{url}: {e}"))
}

/// Download a URL to a file, showing curl's progress bar. Gives up if the transfer
/// stalls (under 1 KB/s for a minute) instead of hanging.
pub fn download_to(url: &str, dest: &Path) -> Result<(), String> {
    let status = Command::new("curl")
        .args(["-fL", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "20"])
        .args(["--speed-limit", "1024", "--speed-time", "60", "-#", "-A", UA, "-o"])
        .arg(dest)
        .arg(url)
        .stdin(Stdio::null())
        .status()
        .map_err(|e| format!("could not start curl: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("download failed: {url}"))
    }
}

/// Can files be created in `dir`? Checked before a long download.
pub fn writable_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let probe = dir.join(format!(".upcheck-probe-{}", std::process::id()));
    std::fs::File::create(&probe).map_err(|e| format!("can't write to {}: {e}", dir.display()))?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// SHA-256 of a file, as lowercase hex.
pub fn sha256(path: &Path) -> Result<String, String> {
    let p = path.to_str().ok_or("path is not valid UTF-8")?;
    let out = run(120, "sha256sum", &["--", p])?;
    out.split_whitespace().next().map(str::to_lowercase).ok_or_else(|| "sha256sum printed nothing".into())
}

/// Strip whitespace and a leading `v` ("v1.2" -> "1.2"); nothing else.
pub fn strip_v(v: &str) -> String {
    let v = v.trim();
    v.strip_prefix(['v', 'V']).filter(|r| r.starts_with(|c: char| c.is_ascii_digit())).unwrap_or(v).to_string()
}

/// `strip_v`, plus a leading name such as "release-" or "t3code-v" ("t3code-v0.1.15" -> "0.1.15").
/// A prefix is only dropped when it holds no digits or a `v` follows it, so "git20240101-1"
/// and "r35-1" keep their numbers.
pub fn clean(v: &str) -> String {
    let v = v.trim();
    if v.strip_prefix(['v', 'V']).unwrap_or(v).starts_with(|c: char| c.is_ascii_digit()) {
        return strip_v(v);
    }
    v.match_indices(['-', '_', '/'])
        .find_map(|(i, _)| {
            let (prefix, rest) = (&v[..i], &v[i + 1..]);
            let v_next = rest.starts_with(['v', 'V']) && rest[1..].starts_with(|c: char| c.is_ascii_digit());
            let plain = !has_number(prefix) && rest.starts_with(|c: char| c.is_ascii_digit());
            (v_next || plain).then(|| strip_v(rest))
        })
        .unwrap_or_else(|| v.to_string())
}

/// Does the version contain any number at all ("continuous", "latest" don't)?
pub fn has_number(v: &str) -> bool {
    v.chars().any(|c| c.is_ascii_digit())
}

/// RPM's own ordering of "[epoch:]version[-release]": epoch, then version, then release,
/// each compared with rpmvercmp. Releases are only compared when both sides have one.
pub fn rpm_compare(a: &str, b: &str) -> std::cmp::Ordering {
    fn split(s: &str) -> (u64, &str, Option<&str>) {
        let s = s.trim();
        let (epoch, rest) = match s.split_once(':') {
            Some((e, r)) if e.chars().all(|c| c.is_ascii_digit()) && !e.is_empty() => (e.parse().unwrap_or(0), r),
            _ => (0, s),
        };
        match rest.rsplit_once('-') {
            Some((v, r)) => (epoch, v, Some(r)),
            None => (epoch, rest, None),
        }
    }
    let (ea, va, ra) = split(a);
    let (eb, vb, rb) = split(b);
    ea.cmp(&eb).then_with(|| rpmvercmp(va, vb)).then_with(|| match (ra, rb) {
        (Some(x), Some(y)) => rpmvercmp(x, y),
        _ => Ordering::Equal,
    })
}

/// rpm's segment comparison: digits beat letters, numbers compare as numbers,
/// `~` sorts before anything (pre-releases), `^` after (post-release snapshots).
pub fn rpmvercmp(a: &str, b: &str) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    let sep = |c: &u8| !c.is_ascii_alphanumeric() && *c != b'~' && *c != b'^';
    loop {
        while a.first().is_some_and(sep) {
            a = &a[1..];
        }
        while b.first().is_some_and(sep) {
            b = &b[1..];
        }
        match (a.first(), b.first()) {
            (Some(b'~'), Some(b'~')) => {
                a = &a[1..];
                b = &b[1..];
                continue;
            }
            (Some(b'~'), _) => return Ordering::Less,
            (_, Some(b'~')) => return Ordering::Greater,
            (Some(b'^'), Some(b'^')) => {
                a = &a[1..];
                b = &b[1..];
                continue;
            }
            (Some(b'^'), None) => return Ordering::Greater,
            (None, Some(b'^')) => return Ordering::Less,
            (Some(b'^'), _) => return Ordering::Less,
            (_, Some(b'^')) => return Ordering::Greater,
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            _ => {}
        }
        let numeric = a[0].is_ascii_digit();
        let take = |s: &[u8]| s.iter().take_while(|c| if numeric { c.is_ascii_digit() } else { c.is_ascii_alphabetic() }).count();
        let (na, nb) = (take(a), take(b));
        if nb == 0 {
            // Different kinds of segment: a number is newer than letters.
            return if numeric { Ordering::Greater } else { Ordering::Less };
        }
        let (sa, sb) = (&a[..na], &b[..nb]);
        let ord = if numeric {
            let trim = |s: &[u8]| -> Vec<u8> { s.iter().copied().skip_while(|c| *c == b'0').collect() };
            let (ta, tb) = (trim(sa), trim(sb));
            ta.len().cmp(&tb.len()).then_with(|| ta.cmp(&tb))
        } else {
            sa.cmp(sb)
        };
        if ord.is_ne() {
            return ord;
        }
        a = &a[na..];
        b = &b[nb..];
    }
}

/// A version broken into the parts that decide its order.
#[derive(Debug, PartialEq)]
struct Parsed {
    epoch: u64,
    core: Vec<u64>,
    /// Pre-release rank (dev < alpha < beta < pre < rc) and its numbers. `None` = a final release.
    pre: Option<(u8, Vec<u64>)>,
}

fn pre_rank(word: &str) -> Option<u8> {
    match word {
        "dev" | "nightly" | "canary" => Some(0),
        "alpha" => Some(1),
        "beta" => Some(2),
        "pre" | "preview" => Some(3),
        "rc" => Some(4),
        _ => None,
    }
}

/// A Git hash such as "8cc24e8" or "g4f9ec1e": not part of the version's order.
fn is_hash(seg: &str) -> bool {
    let hex = seg.strip_prefix('g').unwrap_or(seg);
    hex.len() >= 7
        && hex.chars().all(|c| c.is_ascii_hexdigit())
        && hex.chars().any(|c| c.is_ascii_alphabetic())
        && hex.chars().any(|c| c.is_ascii_digit())
}

fn parse(v: &str) -> Parsed {
    let v = clean(v).to_lowercase();
    // RPM-style epoch: "1:2.0-3".
    let (epoch, rest) = match v.split_once(':') {
        Some((e, r)) if !e.is_empty() && e.chars().all(|c| c.is_ascii_digit()) => (e.parse().unwrap_or(u64::MAX), r),
        _ => (0, v.as_str()),
    };
    // Build metadata after '+' never affects the order (SemVer).
    let rest = rest.split('+').next().unwrap_or("");
    let mut p = Parsed { epoch, core: vec![], pre: None };
    for seg in rest.split(|c: char| !c.is_ascii_alphanumeric()).filter(|s| !s.is_empty() && !is_hash(s)) {
        // Runs of letters or digits: "1rc2" -> "1", "rc", "2".
        let mut runs: Vec<&str> = vec![];
        let mut start = 0;
        for (i, c) in seg.char_indices().skip(1) {
            let prev = seg[..i].chars().last().unwrap_or(c);
            if prev.is_ascii_digit() != c.is_ascii_digit() {
                runs.push(&seg[start..i]);
                start = i;
            }
        }
        runs.push(&seg[start..]);
        for run in runs {
            if run.starts_with(|c: char| c.is_ascii_digit()) {
                let n = run.parse().unwrap_or(u64::MAX);
                match &mut p.pre {
                    Some((_, nums)) => nums.push(n),
                    None => p.core.push(n),
                }
            } else if let (None, Some(rank)) = (&p.pre, pre_rank(run)) {
                p.pre = Some((rank, vec![]));
            }
        }
    }
    p
}

fn cmp_padded(a: &[u64], b: &[u64]) -> Ordering {
    let len = a.len().max(b.len());
    let get = |v: &[u64], i: usize| v.get(i).copied().unwrap_or(0);
    (0..len).map(|i| get(a, i).cmp(&get(b, i))).find(|o| o.is_ne()).unwrap_or(Ordering::Equal)
}

/// Compare two versions. `None` means they can't be compared (no numbers in one of them).
/// Handles "v" prefixes, RPM epochs ("1:2.0"), build metadata ("+g4f9ec1e") and Git hashes
/// (ignored), and pre-releases ("1.0.0-rc.1" sorts before "1.0.0").
pub fn compare(installed: &str, latest: &str) -> Option<Ordering> {
    if clean(installed) == clean(latest) {
        return Some(Ordering::Equal);
    }
    let (a, b) = (parse(installed), parse(latest));
    if a.core.is_empty() || b.core.is_empty() {
        return None;
    }
    let pre = match (&a.pre, &b.pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some((ra, na)), Some((rb, nb))) => ra.cmp(rb).then_with(|| cmp_padded(na, nb)),
    };
    Some(a.epoch.cmp(&b.epoch).then_with(|| cmp_padded(&a.core, &b.core)).then(pre))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Ordering::*;

    #[test]
    fn compares_versions() {
        assert_eq!(compare("0.17.3", "v0.18.0"), Some(Less));
        assert_eq!(compare("v0.1.15", "0.1.15"), Some(Equal));
        assert_eq!(compare("1.2", "1.2.0"), Some(Equal));
        assert_eq!(compare("v0.2026.12.02.08.21.stable_02", "v0.2026.12.09.08.21.stable_01"), Some(Less));
        assert_eq!(compare("0.2026.12.02.08.21.stable_01", "0.2026.12.02.08.21.stable_02"), Some(Less));
        assert_eq!(compare("26.1201.41126", "26.1021.22027"), Some(Greater));
        assert_eq!(compare("abc", "1.0"), None);
    }

    #[test]
    fn pre_releases_sort_before_releases() {
        assert_eq!(compare("1.0.0-beta.2", "1.0.0"), Some(Less));
        assert_eq!(compare("1.0.0-alpha", "1.0.0"), Some(Less));
        assert_eq!(compare("1.0.0-rc.1", "1.0.0-rc.2"), Some(Less));
        assert_eq!(compare("1.0.0-beta.9", "1.0.0-rc.1"), Some(Less));
        assert_eq!(compare("1.0.0rc1", "1.0.0"), Some(Less));
        assert_eq!(compare("1.0.0", "1.0.1-beta"), Some(Less));
    }

    #[test]
    fn ignores_build_metadata_and_hashes() {
        assert_eq!(compare("0.131.0+g4f9ec1e", "0.131.0+g1a2b3c4"), Some(Equal));
        assert_eq!(compare("0.131.0+g4f9ec1e", "0.132.0+g1a2b3c4"), Some(Less));
        assert_eq!(compare("2026.12.07.1821-8cc24e8", "2026.12.08.1245-89e405e2b"), Some(Less));
    }

    #[test]
    fn rpm_epoch_and_release() {
        assert_eq!(compare("1.2-1", "1.2-2"), Some(Less));
        assert_eq!(compare("1:1.0-1", "2.0-1"), Some(Greater));
        assert_eq!(compare("26.1201.41126-1", "26.1201.41126-1"), Some(Equal));
    }

    #[test]
    fn cleans_versions() {
        assert_eq!(clean(" v1.2 "), "1.2");
        assert_eq!(clean("version"), "version");
        assert_eq!(clean("t3code-v0.1.15"), "0.1.15");
        assert_eq!(clean("release_2.0"), "2.0");
        assert_eq!(clean("git20240101-1"), "git20240101-1");
        assert_eq!(clean("r35-1"), "r35-1");
        assert_eq!(clean("x86-64-v1.2.3"), "1.2.3");
        assert_eq!(strip_v("beta-2.0"), "beta-2.0");
        assert_eq!(compare("git20240101-1", "git20250101-1"), Some(Less));
        assert_eq!(clean("continuous"), "continuous");
        assert_eq!(clean("0.2026.12.02.08.21.stable_02"), "0.2026.12.02.08.21.stable_02");
        assert!(!has_number("continuous"));
    }

    #[test]
    fn rpm_order() {
        assert_eq!(rpm_compare("1.2-10", "1.2.1-1"), Less);
        assert_eq!(rpm_compare("1.2-1.fc45", "1.2.1-1.fc45"), Less);
        assert_eq!(rpm_compare("1.2-9", "1.2.0-1"), Less);
        assert_eq!(rpm_compare("1.2-2", "1.2-10"), Less);
        assert_eq!(rpm_compare("1:1.0-1", "2.0-1"), Greater);
        assert_eq!(rpm_compare("1.0~rc1-1", "1.0-1"), Less);
        assert_eq!(rpm_compare("1.0^20260101-1", "1.0-1"), Greater);
        assert_eq!(rpm_compare("1.0a-1", "1.0-1"), Greater);
        assert_eq!(rpm_compare("1.0-1", "1.0.a-1"), Less);
        assert_eq!(rpm_compare("v0.2026.12.02.08.21.stable_02-1", "v0.2026.12.02.08.21.stable_02-1"), Equal);
        assert_eq!(rpm_compare("26.1201.41126-1", "26.1201.41126-2"), Less);
        assert_eq!(rpm_compare("010", "10"), Equal);
    }
}
