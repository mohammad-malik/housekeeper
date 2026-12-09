//! Small helpers: running programs, downloading, paths and version comparison.

use std::cmp::Ordering;
use std::io::Write;
use std::path::PathBuf;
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

/// Is a program available on PATH?
pub fn have(prog: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|d| d.join(prog).is_file()))
        .unwrap_or(false)
}

/// Run a program under `timeout`, returning its raw output whatever the exit code.
pub fn run_raw(secs: u32, prog: &str, args: &[&str]) -> Result<Output, String> {
    let out = Command::new("timeout")
        .arg(secs.to_string())
        .arg(prog)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not start {prog}: {e}"))?;
    if out.status.code() == Some(124) {
        return Err(format!("{prog} took longer than {secs}s"));
    }
    Ok(out)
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

/// Feed `input` to a program's stdin and return its stdout (used for gzip / zstd).
pub fn pipe(prog: &str, args: &[&str], input: Vec<u8>) -> Result<Vec<u8>, String> {
    let mut child = Command::new(prog)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start {prog}: {e}"))?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let _ = writer.join();
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(failure(prog, &out))
    }
}

const UA: &str = "upcheck/0.1 (update checker)";

/// Download a URL into memory with curl.
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let auth: String;
    let mut args = vec!["-fsSL", "--proto", "=https", "--max-time", "25", "-A", UA];
    if url.starts_with("https://api.github.com/") {
        if let Ok(token) = std::env::var("GITHUB_TOKEN") {
            auth = format!("Authorization: Bearer {token}");
            args.extend(["-H", auth.as_str()]);
        }
    }
    args.push(url);
    run_bytes(30, "curl", &args).map_err(|e| {
        if url.starts_with("https://api.github.com/") && (e.contains("403") || e.contains("429")) {
            "GitHub's hourly limit was hit. Wait an hour, or set GITHUB_TOKEN.".to_string()
        } else {
            format!("download failed: {url} ({e})")
        }
    })
}

pub fn fetch_json(url: &str) -> Result<serde_json::Value, String> {
    let body = fetch(url)?;
    serde_json::from_slice(&body).map_err(|e| format!("bad JSON from {url}: {e}"))
}

/// Download a URL to a file, showing curl's progress bar.
pub fn download_to(url: &str, dest: &std::path::Path) -> Result<(), String> {
    let status = Command::new("curl")
        .args(["-fL", "--proto", "=https", "-#", "-A", UA, "-o"])
        .arg(dest)
        .arg(url)
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("download failed: {url}"))
    }
}

/// Strip whitespace and a leading `v` from a version string.
pub fn clean(v: &str) -> String {
    let v = v.trim();
    v.strip_prefix(['v', 'V'])
        .filter(|r| r.starts_with(|c: char| c.is_ascii_digit()))
        .unwrap_or(v)
        .to_string()
}

/// All runs of digits in a version string, e.g. "v0.2026.12.02.stable_02" -> [0, 2026, 12, 2, 2].
fn numbers(v: &str) -> Vec<u64> {
    v.split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect()
}

/// Compare two versions by their numbers. `None` means they can't be compared.
pub fn compare(installed: &str, latest: &str) -> Option<Ordering> {
    let (a, b) = (clean(installed), clean(latest));
    if a == b {
        return Some(Ordering::Equal);
    }
    let (mut x, mut y) = (numbers(&a), numbers(&b));
    if x.is_empty() || y.is_empty() {
        return None;
    }
    let len = x.len().max(y.len());
    x.resize(len, 0);
    y.resize(len, 0);
    Some(x.cmp(&y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert_eq!(compare("0.17.3", "v0.18.0"), Some(Ordering::Less));
        assert_eq!(compare("v0.1.15", "0.1.15"), Some(Ordering::Equal));
        assert_eq!(compare("1.2", "1.2.0"), Some(Ordering::Equal));
        assert_eq!(
            compare("v0.2026.12.02.08.21.stable_02", "v0.2026.12.09.08.21.stable_01"),
            Some(Ordering::Less)
        );
        assert_eq!(compare("26.1201.41126", "26.1021.22027"), Some(Ordering::Greater));
        assert_eq!(compare("abc", "1.0"), None);
    }

    #[test]
    fn cleans_versions() {
        assert_eq!(clean(" v1.2 "), "1.2");
        assert_eq!(clean("version"), "version");
    }
}
