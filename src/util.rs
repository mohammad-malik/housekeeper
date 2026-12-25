//! Small helpers: running programs, downloading, paths and version comparison.

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::io::{BufReader, BufWriter, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{OnceLock, RwLock};
use std::time::Duration;
use wait_timeout::ChildExt;

/// A stable 64-bit FNV-1a hash, so cache names stay the same between runs and Rust versions.
pub fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf29ce484222325, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
}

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

/// One shell word for `s`, keeping its case (for file paths): bare when safe, else single-quoted.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./~+".contains(c)) && !s.starts_with('~') {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// An XDG base folder such as `XDG_STATE_HOME`, ignoring empty or relative values as the spec says.
pub fn xdg_dir(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| expand(fallback))
}

/// Is a program available on PATH? Cached for the lifetime of the process.
pub fn have(prog: &str) -> bool {
    static CACHE: OnceLock<RwLock<HashMap<String, bool>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Ok(map) = cache.read() {
        if let Some(&hit) = map.get(prog) {
            return hit;
        }
    }
    let found = std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|d| d.join(prog).is_file()))
        .unwrap_or(false);
    if let Ok(mut map) = cache.write() {
        map.insert(prog.to_string(), found);
    }
    found
}

/// A command with untranslated output so it can be parsed.
fn command(prog: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(prog);
    cmd.args(args)
        .env("LC_ALL", "C.UTF-8")
        .env_remove("LANGUAGE")
        // `brew outdated` would otherwise run `brew update` first, changing Homebrew itself.
        .env("HOMEBREW_NO_AUTO_UPDATE", "1");
    cmd
}

fn wait_with_timeout(
    mut child: std::process::Child,
    prog: &str,
    secs: u32,
) -> Result<Output, String> {
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let t_out = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let t_err = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf);
        buf
    });
    let status = match child.wait_timeout(Duration::from_secs(secs as u64)) {
        Ok(Some(status)) => status,
        Ok(None) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = t_out.join();
            let _ = t_err.join();
            return Err(format!("{prog} took longer than {secs}s"));
        }
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = t_out.join();
            let _ = t_err.join();
            return Err(format!("could not wait for {prog}: {e}"));
        }
    };
    Ok(Output {
        status,
        stdout: t_out.join().unwrap_or_default(),
        stderr: t_err.join().unwrap_or_default(),
    })
}

/// Run a program with a timeout, returning its raw output whatever the exit code.
pub fn run_raw(secs: u32, prog: &str, args: &[&str]) -> Result<Output, String> {
    let child = command(prog, args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start {prog}: {e}"))?;
    wait_with_timeout(child, prog, secs)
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

/// Feed `input` to a program's stdin with a timeout and return its stdout.
pub fn run_input(secs: u32, prog: &str, args: &[&str], input: Vec<u8>) -> Result<Vec<u8>, String> {
    let mut child = command(prog, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start {prog}: {e}"))?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let out = wait_with_timeout(child, prog, secs);
    let _ = writer.join();
    let out = out?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(failure(prog, &out))
    }
}

/// Decompress with gzip (in-process) or zstd / xz / bzip2 (`-dc`).
pub fn pipe(prog: &str, input: Vec<u8>) -> Result<Vec<u8>, String> {
    if prog == "gzip" {
        let mut decoder = flate2::read::GzDecoder::new(&input[..]);
        let mut out = Vec::with_capacity(input.len().saturating_mul(4));
        decoder.read_to_end(&mut out).map_err(|e| format!("gzip: {e}"))?;
        return Ok(out);
    }
    run_input(60, prog, &["-dc"], input)
}

pub const UA: &str = "housekeeper/0.1 (update checker)";

/// Shared async runtime for the pooled HTTP/2 client.
pub fn http_runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("failed to build tokio runtime")
    })
}

fn https_redirect_policy(max: usize) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= max {
            attempt.error("too many redirects")
        } else if attempt.url().scheme() != "https" {
            attempt.error("refused redirect to non-https URL")
        } else {
            attempt.follow()
        }
    })
}

/// Shared pooled HTTP/2 client (HTTPS-only, follows up to 10 HTTPS redirects).
pub fn http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(UA)
            .https_only(true)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(45))
            .pool_max_idle_per_host(16)
            .tcp_nodelay(true)
            .redirect(https_redirect_policy(10))
            .build()
            .expect("failed to build HTTP client")
    })
}

/// Shared pooled HTTP/2 client that never follows redirects (for 1-RTT redirect checks and OCI HEAD).
pub fn http_client_no_redirect() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(UA)
            .https_only(true)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(20))
            .pool_max_idle_per_host(16)
            .tcp_nodelay(true)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("failed to build no-redirect HTTP client")
    })
}

/// Shared pooled client for large streaming downloads (no total timeout; stalls checked per chunk).
fn http_download_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(UA)
            .https_only(true)
            .connect_timeout(Duration::from_secs(20))
            .pool_max_idle_per_host(8)
            .tcp_nodelay(true)
            .redirect(https_redirect_policy(10))
            .build()
            .expect("failed to build download HTTP client")
    })
}

fn github_token(url: &str) -> Option<String> {
    if !url.starts_with("https://api.github.com/") {
        return None;
    }
    std::env::var("GITHUB_TOKEN").ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

fn format_reqwest_error(url: &str, e: &reqwest::Error) -> String {
    if e.is_timeout() {
        return format!("download failed: {url} (request timed out)");
    }
    let msg = e.to_string();
    if e.is_connect() && (msg.contains("dns") || msg.contains("lookup") || msg.contains("resolve")) {
        return format!("download failed: {url} (could not resolve host: {msg})");
    }
    format!("download failed: {url} ({msg})")
}

fn format_http_status(url: &str, status: reqwest::StatusCode) -> String {
    let code = status.as_u16();
    if url.starts_with("https://api.github.com/") && (code == 403 || code == 429) {
        return "GitHub's API hourly limit was hit. Wait an hour, or set GITHUB_TOKEN.".to_string();
    }
    if url.starts_with("https://api.github.com/") && code == 401 {
        return "GitHub's API refused GITHUB_TOKEN (expired or wrong?).".to_string();
    }
    let reason = status.canonical_reason().unwrap_or("");
    if reason.is_empty() {
        format!("download failed: {url} (error: {code})")
    } else {
        format!("download failed: {url} (error: {code} {reason})")
    }
}

/// Download a URL into memory using the shared HTTP/2 connection pool.
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err(format!("download failed: {url} (only https:// is allowed)"));
    }
    let url_s = url.to_string();
    http_runtime().block_on(async move {
        let mut req = http_client().get(&url_s);
        if let Some(tok) = github_token(&url_s) {
            req = req.bearer_auth(tok);
        }
        let resp = req.send().await.map_err(|e| format_reqwest_error(&url_s, &e))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(format_http_status(&url_s, status));
        }
        resp.bytes().await.map(|b| b.to_vec()).map_err(|e| format_reqwest_error(&url_s, &e))
    })
}

#[derive(serde::Serialize, serde::Deserialize)]
struct HttpCacheEntry {
    etag: Option<String>,
    last_modified: Option<String>,
    body: String,
}

fn http_cache_path(url: &str) -> PathBuf {
    crate::config::cache_dir().join("http").join(format!("{:016x}.json", fnv1a(url.as_bytes())))
}

/// Conditional HTTP GET backed by ETag / Last-Modified on disk.
/// Ideal for JSON version manifests and repomd.xml where 304 Not Modified avoids body transfer.
pub fn fetch_cached(url: &str) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err(format!("download failed: {url} (only https:// is allowed)"));
    }
    let cache_path = http_cache_path(url);
    let cached: Option<HttpCacheEntry> = std::fs::read(&cache_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());

    let url_s = url.to_string();
    let etag = cached.as_ref().and_then(|c| c.etag.clone());
    let last_mod = cached.as_ref().and_then(|c| c.last_modified.clone());

    let fetched = http_runtime().block_on(async move {
        let mut req = http_client().get(&url_s);
        if let Some(tok) = github_token(&url_s) {
            req = req.bearer_auth(tok);
        }
        if let Some(ref e) = etag {
            req = req.header(reqwest::header::IF_NONE_MATCH, e);
        }
        if let Some(ref lm) = last_mod {
            req = req.header(reqwest::header::IF_MODIFIED_SINCE, lm);
        }
        let resp = req.send().await.map_err(|e| format_reqwest_error(&url_s, &e))?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(format_http_status(&url_s, status));
        }
        let new_etag = resp.headers().get(reqwest::header::ETAG).and_then(|v| v.to_str().ok()).map(str::to_string);
        let new_lm = resp.headers().get(reqwest::header::LAST_MODIFIED).and_then(|v| v.to_str().ok()).map(str::to_string);
        let bytes = resp.bytes().await.map(|b| b.to_vec()).map_err(|e| format_reqwest_error(&url_s, &e))?;
        Ok(Some((bytes, new_etag, new_lm)))
    })?;

    match fetched {
        None => {
            if let Some(c) = cached {
                Ok(c.body.into_bytes())
            } else {
                fetch(url)
            }
        }
        Some((bytes, new_etag, new_lm)) => {
            if (new_etag.is_some() || new_lm.is_some()) && bytes.len() <= 2 * 1024 * 1024 {
                if let Ok(body) = std::str::from_utf8(&bytes) {
                    let entry = HttpCacheEntry { etag: new_etag, last_modified: new_lm, body: body.to_string() };
                    if let Ok(json) = serde_json::to_vec(&entry) {
                        let _ = write_cache_atomic(&cache_path, &json);
                    }
                }
            }
            Ok(bytes)
        }
    }
}

/// Atomically write a cache file (best-effort; ignores errors if cache dir isn't writable).
pub fn write_cache_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tid = fnv1a(format!("{:?}", std::thread::current().id()).as_bytes());
    let tmp = path.with_file_name(format!(".{name}.{}.{:x}.tmp", std::process::id(), tid));
    if let Err(e) = std::fs::write(&tmp, data) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

pub fn fetch_json(url: &str) -> Result<serde_json::Value, String> {
    let body = fetch_cached(url)?;
    serde_json::from_slice(&body).map_err(|e| format!("bad JSON from {url}: {e}"))
}

/// Resolve a redirect `Location` header against `base`, enforcing HTTPS.
fn resolve_https_redirect(base: &str, location: &str) -> Result<String, String> {
    let base_url = reqwest::Url::parse(base).map_err(|e| format!("{base}: {e}"))?;
    let next = base_url.join(location).map_err(|e| format!("{base}: bad redirect ({e})"))?;
    if next.scheme() != "https" {
        return Err(format!("{base}: refused redirect to non-https URL"));
    }
    Ok(next.into())
}

/// The URL a page ends up at after following redirects (HEAD requests only).
/// Stops early as soon as `stop(&url)` returns true, saving a full round-trip on GitHub tags!
pub fn final_url_until(url: &str, stop: impl Fn(&str) -> bool) -> Result<String, String> {
    if !url.starts_with("https://") {
        return Err(format!("{url}: only https:// is allowed"));
    }
    let start = url.to_string();
    http_runtime().block_on(async move {
        let client = http_client_no_redirect();
        let mut cur = start;
        for _ in 0..=5 {
            let resp = client.head(&cur).send().await.map_err(|e| format!("{cur}: {e}"))?;
            let status = resp.status();
            if status.is_redirection() {
                let Some(loc) = resp.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()) else {
                    return Ok(cur);
                };
                let next = resolve_https_redirect(&cur, loc)?;
                if stop(&next) {
                    return Ok(next);
                }
                cur = next;
                continue;
            }
            if status.is_success() {
                return Ok(cur);
            }
            let reason = status.canonical_reason().unwrap_or("");
            return Err(format!("{cur}: error: {} {reason}", status.as_u16()));
        }
        Err(format!("{cur}: too many redirects"))
    })
}

/// Names a file: when it appears while a download runs, the download stops. Set by the window,
/// which also gets progress as text then.
pub const STOP_ENV: &str = "HOUSEKEEPER_STOP_FILE";
/// Printed when that happened.
pub const STOPPED: &str = "Stopped before anything was changed.";

/// Ends the program when the window asks, but only while a download runs: nothing has been
/// replaced by then. Once `finish` says true, a later request does nothing.
struct StopWatch(std::sync::Arc<std::sync::atomic::AtomicU8>);

impl StopWatch {
    fn start(file: PathBuf, dest: PathBuf) -> StopWatch {
        use std::sync::atomic::{AtomicU8, Ordering::SeqCst};
        let state = std::sync::Arc::new(AtomicU8::new(0));
        let seen = state.clone();
        std::thread::spawn(move || {
            while seen.load(SeqCst) == 0 {
                if file.exists() {
                    // Only one of this and `finish` wins.
                    if seen.compare_exchange(0, 1, SeqCst, SeqCst).is_ok() {
                        let _ = std::fs::remove_file(&dest);
                        if let Some(dir) = dest.parent() {
                            // Only an empty folder goes.
                            let _ = std::fs::remove_dir(dir);
                        }
                        println!("\n{STOPPED}");
                        std::process::exit(130);
                    }
                    return;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
        });
        StopWatch(state)
    }

    /// The download is over: from here the update runs to its end. Never returns when it was stopped.
    fn finish(self) {
        use std::sync::atomic::Ordering::SeqCst;
        if self.0.compare_exchange(0, 2, SeqCst, SeqCst).is_err() {
            // The other thread is ending the program.
            loop {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

/// Download a URL to a file, hashing its SHA-256 on the fly in a single streaming pass.
/// Gives up if the transfer stalls (no bytes for 60s) instead of hanging.
pub fn download_to_with_sha256(url: &str, dest: &Path) -> Result<String, String> {
    if !url.starts_with("https://") {
        return Err(format!("download failed: {url} (only https:// is allowed)"));
    }
    let url_s = url.to_string();
    let dest = dest.to_path_buf();
    let tty = std::io::stderr().is_terminal();
    let window = std::env::var_os(STOP_ENV).map(PathBuf::from);
    let watch = window.clone().map(|file| StopWatch::start(file, dest.clone()));

    let result = http_runtime().block_on(async move {
        let resp = http_download_client()
            .get(&url_s)
            .send()
            .await
            .map_err(|e| format_reqwest_error(&url_s, &e))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(format_http_status(&url_s, status));
        }
        let total = resp.content_length();
        let file = std::fs::File::create(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        let mut writer = BufWriter::with_capacity(256 * 1024, file);
        let mut hasher = Sha256::new();
        let mut stream = resp.bytes_stream();
        let mut downloaded: u64 = 0;
        let mut last_pct: u64 = 101;

        while let Some(item) = tokio::time::timeout(Duration::from_secs(60), stream.next())
            .await
            .map_err(|_| format!("download failed: {url_s} (timed out)"))?
        {
            let chunk = item.map_err(|e| format_reqwest_error(&url_s, &e))?;
            writer.write_all(&chunk).map_err(|e| format!("{}: {e}", dest.display()))?;
            hasher.update(&chunk);
            downloaded += chunk.len() as u64;
            if window.is_some() {
                // One line, rewritten, as in a terminal.
                let pct = total.filter(|&t| t > 0).map_or(downloaded / 1_000_000, |t| (downloaded.saturating_mul(100) / t).min(100));
                if pct != last_pct {
                    last_pct = pct;
                    let mb = downloaded as f64 / 1e6;
                    let _ = match total.filter(|&t| t > 0) {
                        Some(t) => write!(std::io::stderr(), "\rDownloading {mb:.1} of {:.1} MB, {pct}%", t as f64 / 1e6),
                        None => write!(std::io::stderr(), "\rDownloading {mb:.0} MB"),
                    };
                }
            } else if tty {
                if let Some(t) = total.filter(|&t| t > 0) {
                    let pct = (downloaded.saturating_mul(100) / t).min(100);
                    if pct != last_pct {
                        last_pct = pct;
                        let _ = write!(std::io::stderr(), "\r  {pct:3}% ({:.1} / {:.1} MB)", downloaded as f64 / 1e6, t as f64 / 1e6);
                        let _ = std::io::stderr().flush();
                    }
                }
            }
        }
        if (tty || window.is_some()) && last_pct != 101 {
            let _ = writeln!(std::io::stderr());
        }
        writer.flush().map_err(|e| format!("{}: {e}", dest.display()))?;
        let digest = hasher.finalize();
        Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
    });
    if let Some(w) = watch {
        w.finish();
    }
    result
}

/// Can files be created in `dir`? Checked before a long download.
pub fn writable_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let probe = dir.join(format!(".housekeeper-probe-{}", std::process::id()));
    std::fs::File::create(&probe).map_err(|e| format!("can't write to {}: {e}", dir.display()))?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// SHA-256 of a file, as lowercase hex (pure Rust, buffered, no subprocess).
pub fn sha256(path: &Path) -> Result<String, String> {
    let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut reader = BufReader::with_capacity(256 * 1024, f);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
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

/// A version as shown: `clean`, without build metadata ("0.132.0+g6db2b82" -> "0.132.0"),
/// which comparisons ignore anyway. Build IDs (`exact`) keep everything but a leading "v".
pub fn shown(v: &str, exact: bool) -> String {
    if exact {
        return strip_v(v);
    }
    let v = clean(v);
    match v.split_once('+') {
        Some((base, _)) if base.ends_with(|c: char| c.is_ascii_digit()) => base.to_string(),
        _ => v,
    }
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
            fn trim(s: &[u8]) -> &[u8] {
                let first = s.iter().position(|&c| c != b'0').unwrap_or(s.len());
                &s[first..]
            }
            let (ta, tb) = (trim(sa), trim(sb));
            ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb))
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
    fn quotes_paths_keeping_case() {
        assert_eq!(shell_quote("/home/Me/Apps/App.AppImage"), "/home/Me/Apps/App.AppImage");
        assert_eq!(shell_quote("/home/me/My Apps/it's.AppImage"), r"'/home/me/My Apps/it'\''s.AppImage'");
        assert_eq!(shell_quote("~/x"), "'~/x'");
    }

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
    fn shows_versions_without_build_metadata() {
        assert_eq!(shown("0.132.0+g6db2b82", false), "0.132.0");
        assert_eq!(shown("v1.2.3", false), "1.2.3");
        assert_eq!(shown("0.132.0+g6db2b82", true), "0.132.0+g6db2b82");
        assert_eq!(shown("c++", false), "c++");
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

    #[test]
    fn in_process_gzip_and_sha256() {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(b"hello lightning fast housekeeper").unwrap();
        let gz = enc.finish().unwrap();
        assert_eq!(pipe("gzip", gz).unwrap(), b"hello lightning fast housekeeper");

        let p = std::env::temp_dir().join(format!("housekeeper-sha-test-{}", std::process::id()));
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(sha256(&p).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let _ = std::fs::remove_file(&p);

        assert_eq!(
            resolve_https_redirect("https://github.com/o/r/releases/latest", "/o/r/releases/tag/v1.0").unwrap(),
            "https://github.com/o/r/releases/tag/v1.0"
        );
        assert!(resolve_https_redirect("https://github.com/o/r", "http://evil.example/x").is_err());
    }
}
