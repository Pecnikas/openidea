//! The remote audit log: one hash-chained JSON Lines file per remote session, written by the desktop
//! into `<data dir>/remote-activity`. Nothing here deletes or rewrites a record; [`verify_dir`]
//! detects edits, removed records and a cut tail, unless the rest of a file is rewritten with
//! recomputed hashes (the chain is not keyed). Limit: after a restart the next number and the last
//! seal come from the files on disk, so deleting the newest file(s) before the next launch is not
//! detected.

use ide_core::{IdeError, IdeResult};
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use specta::Type;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const VERSION: u8 = 1;
const ZERO: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const CAP_BYTES: u64 = 64 << 20;
const KEEP_NEWEST: usize = 20;
const KEEP_YOUNGER_THAN: Duration = Duration::from_secs(30 * 24 * 3600);
const MAX_PATHS: usize = 64;
const MAX_PATH_CHARS: usize = 1024;
const MAX_ID_CHARS: usize = 128;
const MAX_DOCS: usize = 10_000;
const MAX_RECORDS_READ: usize = 5000;
const MAX_HOST_BYTES: u64 = 16 << 20;
/// The envelope (`v`, `seq`, `ts`, `kind`, `src`, `prev`) around a record body.
const LINE_OVERHEAD: u64 = 110;

/// Where the previous session ended: the number and the hash of its seal record.
#[derive(Clone, Debug, Serialize)]
pub struct After {
    pub session: u32,
    pub seal: String,
}

/// The `start` record: what the session connects to.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Start {
    pub session: u32,
    pub app: String,
    pub server: String,
    pub target: String,
    pub host: String,
    pub project: String,
    pub window: String,
    pub os: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<After>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invoke {
    pub cmd: String,
    pub trust: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub ids: Map<String, Value>,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub ms: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Forward {
    /// `open` or `close`.
    pub action: String,
    /// The host a dev container reaches; absent for the remote host itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_host: Option<String>,
    pub remote_port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_port: Option<u16>,
    /// `user`, `devcontainer` or `webServer`.
    pub cause: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    /// `import` or `download`.
    pub action: String,
    /// Remote side.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    pub local: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub ms: u64,
}

/// A remote plugin asking this machine for a secret or an OAuth listener. Never the value.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Secret {
    /// `read`, `write` or `auth`.
    pub op: String,
    pub plugin: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub granted: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Seal {
    /// Records before this one.
    pub records: u64,
    pub reason: String,
    /// Calls still in flight when the app exited.
    #[serde(skip_serializing_if = "is_zero")]
    pub pending: usize,
    /// Host-originated records left out because the session's budget was spent.
    #[serde(skip_serializing_if = "is_zero")]
    pub dropped: u64,
}

fn is_zero<T: Default + PartialEq>(n: &T) -> bool {
    *n == T::default()
}

#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum Body {
    Start(Start),
    Invoke(Invoke),
    Forward(Forward),
    Transfer(Transfer),
    Secret(Secret),
    Seal(Seal),
}

impl Body {
    fn kind(&self) -> &'static str {
        match self {
            Self::Start(_) => "start",
            Self::Invoke(_) => "invoke",
            Self::Forward(_) => "forward",
            Self::Transfer(_) => "transfer",
            Self::Secret(_) => "secret",
            Self::Seal(_) => "seal",
        }
    }

    fn src(&self) -> &'static str {
        if matches!(self, Self::Secret(_)) { "host" } else { "desktop" }
    }
}

#[derive(Serialize)]
struct Line<'a> {
    v: u8,
    seq: u64,
    ts: u64,
    kind: &'static str,
    src: &'static str,
    prev: &'a str,
    #[serde(flatten)]
    body: &'a Body,
}

struct Writer {
    file: File,
    seq: u64,
    prev: String,
}

impl Writer {
    /// Appends one record and returns the hash of its line.
    fn write(&mut self, body: &Body) -> std::io::Result<String> {
        let line = Line {
            v: VERSION,
            seq: self.seq,
            ts: now_ms(),
            kind: body.kind(),
            src: body.src(),
            prev: &self.prev,
            body,
        };
        let mut bytes = serde_json::to_vec(&line).map_err(std::io::Error::other)?;
        let hash = sha256_hex(&bytes);
        bytes.push(b'\n');
        self.file.write_all(&bytes)?;
        self.seq += 1;
        self.prev.clone_from(&hash);
        Ok(hash)
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(bytes).iter().fold(String::with_capacity(64), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// `yyyymmddThhmmssZ` of Unix seconds (civil-from-days, proleptic Gregorian).
fn utc_stamp(secs: u64) -> String {
    let (days, rest) = ((secs / 86400) as i64, secs % 86400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// `<n:06>-<yyyymmddThhmmssZ>.jsonl` → n.
fn session_number(name: &str) -> Option<u32> {
    let b = name.as_bytes();
    let ok = b.len() == 29
        && b[..6].iter().all(u8::is_ascii_digit)
        && b[6] == b'-'
        && b[7..15].iter().all(u8::is_ascii_digit)
        && b[15] == b'T'
        && b[16..22].iter().all(u8::is_ascii_digit)
        && name.ends_with("Z.jsonl");
    ok.then(|| name[..6].parse().ok()).flatten()
}

#[derive(Default)]
struct DirState {
    next: Option<u32>,
    last_sealed: Option<After>,
    open: HashMap<u32, Weak<AuditSession>>,
    /// Sessions whose file stopped being written (an I/O error), by number, with the error kind.
    stopped: HashMap<u32, String>,
}

/// The audit folder of this app: hands out session numbers and files.
pub struct AuditDir {
    dir: PathBuf,
    state: Mutex<DirState>,
}

impl AuditDir {
    /// Nothing is read or created until a session starts.
    pub fn new(data_dir: &Path) -> Arc<Self> {
        Arc::new(Self { dir: data_dir.join("remote-activity"), state: Mutex::default() })
    }

    pub fn path(&self) -> &Path {
        &self.dir
    }

    /// Session files in this folder, oldest first.
    fn files(&self) -> Vec<(u32, PathBuf)> {
        let mut files: Vec<_> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| Some((session_number(e.file_name().to_str()?)?, e.path())))
            .collect();
        files.sort();
        files
    }

    fn open_sessions(&self) -> Vec<u32> {
        self.state.lock().open.keys().copied().collect()
    }

    /// Creates the next session's file and writes its `start` record.
    pub fn start(self: &Arc<Self>, mut info: Start) -> IdeResult<Arc<AuditSession>> {
        std::fs::create_dir_all(&self.dir)?;
        self.prune();
        let mut state = self.state.lock();
        if state.next.is_none() {
            let files = self.files();
            state.next = Some(files.last().map_or(1, |(n, _)| n + 1));
            state.last_sealed = files
                .iter()
                .rev()
                .find_map(|(n, path)| scan(path, false).seal_hash.map(|seal| After { session: *n, seal }));
        }
        let stamp = utc_stamp(now_ms() / 1000);
        let mut created = None;
        for _ in 0..8 {
            let n = state.next.unwrap_or(1);
            let path = self.dir.join(format!("{n:06}-{stamp}.jsonl"));
            match OpenOptions::new().append(true).create_new(true).open(&path) {
                Ok(file) => {
                    state.next = Some(n + 1);
                    created = Some((n, path, file));
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => state.next = Some(n + 1),
                Err(e) => return Err(IdeError::unavailable(format!("Cannot create a remote activity file: {e}"))),
            }
        }
        let (number, path, file) =
            created.ok_or_else(|| IdeError::unavailable("Cannot create a file in the remote activity folder"))?;
        info.session = number;
        info.after = state.last_sealed.clone();
        info.server = host_text(&info.server);
        info.os = host_text(&info.os);
        let session = Arc::new(AuditSession {
            dir: self.clone(),
            number,
            path,
            writer: Mutex::new(Some(Writer { file, seq: 0, prev: ZERO.into() })),
            reason: Mutex::new(None),
            docs: Mutex::default(),
            in_flight: AtomicUsize::new(0),
            sealed: AtomicBool::new(false),
            host_bytes: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
        });
        state.open.insert(number, Arc::downgrade(&session));
        drop(state);
        session.append(Body::Start(info));
        Ok(session)
    }

    /// Seals every session still open, noting the calls in flight: the app is exiting.
    pub fn seal_open(&self) {
        let open: Vec<_> = self.state.lock().open.values().filter_map(Weak::upgrade).collect();
        for session in open {
            session.set_end_reason("exit");
            session.seal(session.in_flight());
        }
    }

    /// Deletes the oldest session files while the folder is over the cap. Never creates the folder.
    pub fn prune(&self) {
        self.prune_by(CAP_BYTES, KEEP_NEWEST, KEEP_YOUNGER_THAN);
    }

    fn prune_by(&self, cap: u64, keep_newest: usize, keep_younger: Duration) {
        let open = self.open_sessions();
        let files: Vec<_> = self
            .files()
            .into_iter()
            .filter_map(|(n, path)| std::fs::metadata(&path).ok().map(|m| (n, path, m)))
            .collect();
        let mut total: u64 = files.iter().map(|(_, _, m)| m.len()).sum();
        let removable = files.len().saturating_sub(keep_newest);
        for (n, path, meta) in files.into_iter().take(removable) {
            if total <= cap {
                break;
            }
            let young = meta.modified().ok().and_then(|t| t.elapsed().ok()).is_none_or(|age| age < keep_younger);
            if !young && !open.contains(&n) && std::fs::remove_file(&path).is_ok() {
                total -= meta.len();
            }
        }
    }
}

/// One remote session's file. Appends inline; sealed once, then every write is dropped.
pub struct AuditSession {
    dir: Arc<AuditDir>,
    number: u32,
    path: PathBuf,
    writer: Mutex<Option<Writer>>,
    reason: Mutex<Option<&'static str>>,
    docs: Mutex<HashMap<String, String>>,
    in_flight: AtomicUsize,
    sealed: AtomicBool,
    host_bytes: AtomicU64,
    dropped: AtomicU64,
}

/// Counts a call in flight until dropped.
pub struct InFlight<'a>(&'a AtomicUsize);

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl AuditSession {
    pub fn begin_call(&self) -> InFlight<'_> {
        self.in_flight.fetch_add(1, Ordering::Relaxed);
        InFlight(&self.in_flight)
    }

    pub fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::Relaxed)
    }

    pub fn append(&self, body: Body) {
        let mut writer = self.writer.lock();
        if let Some(w) = writer.as_mut()
            && let Err(error) = w.write(&body)
        {
            // A partial line may be on disk: nothing is appended after it.
            *writer = None;
            tracing::warn!(session = self.number, path = %self.path.display(), %error, "cannot write the remote audit log; writing stopped");
            self.dir.state.lock().stopped.insert(self.number, format!("{:?}", error.kind()));
        }
    }

    /// Appends a record whose content the remote host controls: strings are bounded and the session
    /// keeps a byte budget, beyond which records are only counted.
    pub fn append_host(&self, mut body: Body) {
        if let Body::Secret(s) = &mut body {
            s.plugin = host_text(&s.plugin);
            s.name = s.name.as_deref().map(host_text);
        }
        let size = serde_json::to_vec(&body).map_or(0, |b| b.len() as u64) + LINE_OVERHEAD;
        if self.host_bytes.fetch_add(size, Ordering::Relaxed) + size > MAX_HOST_BYTES {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        } else {
            self.append(body);
        }
    }

    /// The first reason set wins; `exit` when none was.
    pub fn set_end_reason(&self, reason: &'static str) {
        self.reason.lock().get_or_insert(reason);
    }

    /// Writes the invoke record of a finished call. `reply`: the result, or the error kind.
    pub fn record_invoke(&self, cmd: &str, trust: &str, args: &Value, reply: Result<&Value, &str>, ms: u64) {
        let (mut paths, ids) = redact(cmd, args);
        if let Ok(result) = reply
            && cmd == "doc_open"
            && let (Some(id), Some(path)) = (result.get("id").map(doc_key), paths.first())
        {
            let mut docs = self.docs.lock();
            if docs.len() < MAX_DOCS {
                docs.insert(id, path.clone());
            }
        } else if cmd.starts_with("doc_")
            && let Some(doc) = ids.get("doc")
            && let Some(path) = self.docs.lock().get(&doc_key(doc)).cloned()
            && !paths.contains(&path)
        {
            paths.push(path);
        }
        self.append(Body::Invoke(Invoke {
            cmd: cmd.to_owned(),
            trust: trust.to_owned(),
            paths,
            ids,
            ok: reply.is_ok(),
            error: reply.err().map(str::to_owned),
            ms,
        }));
    }

    /// Writes the seal and syncs the file; later calls, and writes, do nothing.
    pub fn seal(&self, pending: usize) {
        if self.sealed.swap(true, Ordering::AcqRel) {
            return;
        }
        let writer = self.writer.lock().take();
        let hash = writer.map(|mut w| {
            let reason = (*self.reason.lock()).unwrap_or("exit").to_owned();
            let dropped = self.dropped.load(Ordering::Relaxed);
            w.write(&Body::Seal(Seal { records: w.seq, reason, pending, dropped })).and_then(|hash| {
                w.file.sync_all()?;
                Ok(hash)
            })
        });
        let mut state = self.dir.state.lock();
        state.open.remove(&self.number);
        match hash {
            Some(Ok(seal)) => state.last_sealed = Some(After { session: self.number, seal }),
            Some(Err(error)) => tracing::warn!(session = self.number, %error, "cannot seal the remote audit log"),
            None => {}
        }
        drop(state);
        self.dir.prune();
    }
}

impl Drop for AuditSession {
    fn drop(&mut self) {
        self.seal(0);
    }
}

fn doc_key(id: &Value) -> String {
    id.as_str().map_or_else(|| id.to_string(), str::to_owned)
}

/// A string the remote host chose, kept short and free of control characters and URLs.
fn host_text(s: &str) -> String {
    if !plain(s) {
        "?".into()
    } else if s.chars().count() > MAX_ID_CHARS {
        s.chars().take(MAX_ID_CHARS).chain(['…']).collect()
    } else {
        s.to_owned()
    }
}

fn plain(s: &str) -> bool {
    !s.contains("://") && !s.chars().any(char::is_control)
}

/// `user@host:path`, which `scp` would read as a remote location.
fn scp_like(s: &str) -> bool {
    s.split_once(':').is_some_and(|(host, _)| host.contains('@') && !host.contains('/'))
}

fn is_secret_key(k: &str) -> bool {
    matches!(
        k,
        "password"
            | "passphrase"
            | "secret"
            | "token"
            | "key"
            | "apiKey"
            | "auth"
            | "authorization"
            | "headers"
            | "cookie"
            | "env"
            | "environment"
            | "url"
            | "uri"
            | "command"
            | "commandLine"
            | "args"
            | "text"
            | "content"
            | "contents"
            | "data"
            | "changes"
            | "value"
            | "message"
            | "body"
            | "query"
            | "sql"
            | "patch"
            | "input"
            | "stdin"
    )
}

fn is_path_key(k: &str) -> bool {
    matches!(
        k,
        "path"
            | "paths"
            | "from"
            | "to"
            | "dest"
            | "destination"
            | "source"
            | "cwd"
            | "folder"
            | "root"
            | "dir"
            | "directory"
            | "file"
            | "files"
            | "oldPath"
            | "newPath"
            | "workingDirectory"
    )
}

fn is_id_key(k: &str) -> bool {
    matches!(
        k,
        "id" | "doc"
            | "request"
            | "repo"
            | "branch"
            | "session"
            | "terminal"
            | "run"
            | "task"
            | "scope"
            | "port"
            | "line"
            | "language"
            | "kind"
            | "name"
    )
}

fn is_container_key(k: &str) -> bool {
    matches!(k, "request" | "options" | "config" | "target" | "location" | "spec")
}

/// Commands whose arguments are secrets or free-form input: only the command itself is recorded.
fn no_arguments(cmd: &str) -> bool {
    matches!(
        cmd,
        "db_set_password"
            | "ssh_set_secret"
            | "docker_registry_login"
            | "jupyter_server_add"
            | "agent_set_env"
            | "http_execute"
            | "http_curl"
            | "term_write"
            | "settings_set"
    )
}

#[derive(Default)]
struct Redacted {
    paths: Vec<String>,
    ids: Map<String, Value>,
    more_paths: usize,
}

impl Redacted {
    fn path(&mut self, s: &str) {
        if !plain(s) || scp_like(s) {
            return;
        }
        if self.paths.len() >= MAX_PATHS {
            self.more_paths += 1;
        } else if s.chars().count() > MAX_PATH_CHARS {
            self.paths.push(s.chars().take(MAX_PATH_CHARS).chain(['…']).collect());
        } else {
            self.paths.push(s.to_owned());
        }
    }

    fn walk(&mut self, args: &Value, depth: u8) {
        let Some(map) = args.as_object() else { return };
        for (k, v) in map {
            if is_secret_key(k) {
                continue;
            }
            if is_container_key(k) && v.is_object() {
                if depth < 3 {
                    self.walk(v, depth + 1);
                }
            } else if is_path_key(k) {
                match v {
                    Value::String(s) => self.path(s),
                    Value::Array(items) => items.iter().filter_map(Value::as_str).for_each(|s| self.path(s)),
                    _ => {}
                }
            } else if is_id_key(k) {
                match v {
                    Value::Number(_) | Value::Bool(_) => {
                        self.ids.insert(k.clone(), v.clone());
                    }
                    Value::String(s) if s.chars().count() <= MAX_ID_CHARS && plain(s) => {
                        self.ids.insert(k.clone(), v.clone());
                    }
                    _ => {}
                }
            }
        }
    }
}

/// The paths and ids of a call's arguments: deny by default, an argument is kept only when its key is
/// on an allowlist and its value has the expected shape.
pub fn redact(cmd: &str, args: &Value) -> (Vec<String>, Map<String, Value>) {
    let mut out = Redacted::default();
    if cmd == "settings_set" {
        if let Some(key) =
            args.get("key").and_then(Value::as_str).filter(|k| k.chars().count() <= MAX_ID_CHARS && plain(k))
        {
            out.ids.insert("key".into(), key.into());
        }
    } else if !no_arguments(cmd) {
        out.walk(args, 0);
    }
    if out.more_paths > 0 {
        out.paths.push(format!("…+{}", out.more_paths));
    }
    (out.paths, out.ids)
}

/// The result of checking one session file.
#[derive(Clone, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct VerifyReport {
    pub session: u32,
    pub file: String,
    pub ok: bool,
    pub records: u64,
    pub sealed: bool,
    /// Not sealed yet because the session is running in this app.
    pub in_progress: bool,
    /// The first problem found.
    pub problem: Option<String>,
}

struct Scan {
    report: VerifyReport,
    seal_hash: Option<String>,
    after: Option<(u32, String)>,
}

fn scan(path: &Path, in_progress: bool) -> Scan {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
    let mut report = VerifyReport {
        session: session_number(&name).unwrap_or(0),
        file: name,
        ok: false,
        records: 0,
        sealed: false,
        in_progress,
        problem: None,
    };
    let (mut seal_hash, mut after) = (None, None);
    report.problem = match std::fs::read(path) {
        Err(e) => Some(format!("cannot read the file: {e}")),
        Ok(bytes) => check_lines(&bytes, &mut report, &mut seal_hash, &mut after, in_progress),
    };
    report.ok = report.problem.is_none();
    Scan { report, seal_hash, after }
}

fn check_lines(
    bytes: &[u8],
    report: &mut VerifyReport,
    seal_hash: &mut Option<String>,
    after: &mut Option<(u32, String)>,
    in_progress: bool,
) -> Option<String> {
    if bytes.is_empty() {
        return Some("the file is empty".into());
    }
    let mut prev = ZERO.to_owned();
    let mut lines = bytes.split(|b| *b == b'\n').peekable();
    let mut seq = 0u64;
    while let Some(line) = lines.next() {
        if lines.peek().is_none() {
            if !line.is_empty() {
                return Some(format!("line {}: incomplete, the file was cut", seq + 1));
            }
            break;
        }
        let at = seq + 1;
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            return Some(format!("line {at}: not a record"));
        };
        if report.sealed {
            return Some(format!("line {at}: a record after the seal"));
        }
        if record["seq"].as_u64() != Some(seq) {
            return Some(format!("line {at}: seq {}, expected {seq}", record["seq"]));
        }
        if record["prev"].as_str() != Some(&prev) {
            return Some(format!("line {at}: the chain breaks here, the previous record was edited or removed"));
        }
        let kind = record["kind"].as_str().unwrap_or_default();
        if seq == 0 {
            if kind != "start" {
                return Some("line 1: the first record is not a start".into());
            }
            *after = record["after"]["session"]
                .as_u64()
                .zip(record["after"]["seal"].as_str())
                .map(|(n, h)| (n as u32, h.to_owned()));
        }
        prev = sha256_hex(line);
        if kind == "seal" {
            if record["records"].as_u64() != Some(seq) {
                return Some(format!("line {at}: the seal counts {} records, found {seq}", record["records"]));
            }
            report.sealed = true;
            *seal_hash = Some(prev.clone());
        }
        seq += 1;
    }
    report.records = seq;
    (!report.sealed && !in_progress)
        .then(|| "not sealed: the IDE exited abnormally or the end of the file was removed".to_owned())
}

/// Checks every session file, the numbering and the links between sessions.
pub fn verify_dir(dir: &AuditDir) -> Vec<VerifyReport> {
    let open = dir.open_sessions();
    let stopped = dir.state.lock().stopped.clone();
    let scans: Vec<_> = dir
        .files()
        .into_iter()
        .map(|(n, path)| {
            let mut s = scan(&path, open.contains(&n));
            if let Some(kind) = stopped.get(&n) {
                s.report.ok = false;
                s.report.problem = Some(format!("writing stopped: {kind}; the end of this file is missing"));
            }
            s
        })
        .collect();
    let mut reports: Vec<VerifyReport> = Vec::new();
    let Some((lowest, highest)) = scans.first().zip(scans.last()).map(|(a, b)| (a.report.session, b.report.session))
    else {
        return reports;
    };
    let missing = |n: u32, why: String| VerifyReport {
        session: n,
        file: String::new(),
        ok: false,
        records: 0,
        sealed: false,
        in_progress: false,
        problem: Some(why),
    };
    let by_number: HashMap<u32, &Scan> = scans.iter().map(|s| (s.report.session, s)).collect();
    for n in lowest..=highest {
        if !by_number.contains_key(&n) {
            reports.push(missing(n, format!("session {n:06} is missing")));
        }
    }
    for s in &scans {
        let mut report = s.report.clone();
        if let (true, Some((m, seal))) = (report.ok, &s.after) {
            match by_number.get(m) {
                Some(prev) if prev.seal_hash.as_ref() != Some(seal) => {
                    report.problem = Some(format!("session {m:06} is not the one this session followed"));
                }
                // Inside the numbering it is reported as a gap; retention may have removed older ones
                // only when it had 20 newer files to keep.
                None if *m < lowest && scans.len() < KEEP_NEWEST => {
                    reports.push(missing(*m, format!("session {m:06} is missing")));
                }
                _ => {}
            }
            report.ok = report.problem.is_none();
        }
        reports.push(report);
    }
    reports.sort_by_key(|r| r.session);
    reports
}

/// One session in the viewer's list.
#[derive(Clone, Debug, Default, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub session: u32,
    pub file: String,
    /// Unix milliseconds of the `start` record.
    pub start: u64,
    pub target: String,
    pub host: String,
    pub project: String,
    pub window: String,
    pub records: u64,
    pub sealed: bool,
    pub open: bool,
}

/// The first and the last line of a file and its line count, without parsing any.
fn first_last(path: &Path) -> (Vec<u8>, Vec<u8>, u64) {
    let Ok(file) = File::open(path) else { return Default::default() };
    let mut reader = std::io::BufReader::new(file);
    let (mut first, mut last, mut line) = (Vec::new(), Vec::new(), Vec::new());
    let mut count = 0;
    while reader.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
        if count == 0 {
            first.clone_from(&line);
        }
        std::mem::swap(&mut last, &mut line);
        line.clear();
        count += 1;
    }
    (first, last, count)
}

pub fn list_sessions(dir: &AuditDir) -> Vec<SessionSummary> {
    let open = dir.open_sessions();
    dir.files()
        .into_iter()
        .map(|(n, path)| {
            let (first, last, records) = first_last(&path);
            let first: Value = serde_json::from_slice(&first).unwrap_or_default();
            let last: Value = serde_json::from_slice(&last).unwrap_or_default();
            let text_of = |k: &str| first[k].as_str().unwrap_or_default().to_owned();
            SessionSummary {
                session: n,
                file: path.file_name().and_then(|f| f.to_str()).unwrap_or_default().to_owned(),
                start: first["ts"].as_u64().unwrap_or(0),
                target: text_of("target"),
                host: text_of("host"),
                project: text_of("project"),
                window: text_of("window"),
                records,
                sealed: last["kind"] == "seal",
                open: open.contains(&n),
            }
        })
        .collect()
}

/// The latest records of session `n`, one JSON text each.
pub fn read_records(dir: &AuditDir, n: u32) -> Vec<String> {
    let Some((_, path)) = dir.files().into_iter().find(|(m, _)| *m == n) else { return Vec::new() };
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<_> = text.lines().collect();
    lines[lines.len().saturating_sub(MAX_RECORDS_READ)..].iter().map(|l| (*l).to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn start_info() -> Start {
        Start { app: "1".into(), target: "ssh".into(), host: "u@h:22".into(), project: "/p".into(), ..Start::default() }
    }

    fn verify_file(path: &Path, in_progress: bool) -> VerifyReport {
        scan(path, in_progress).report
    }

    fn invoke(session: &AuditSession, cmd: &str, args: Value) {
        session.record_invoke(cmd, "trusted", &args, Ok(&Value::Null), 1);
    }

    fn lines(path: &Path) -> Vec<String> {
        std::fs::read_to_string(path).unwrap().lines().map(str::to_owned).collect()
    }

    fn write_lines(path: &Path, lines: &[String]) {
        std::fs::write(path, lines.join("\n") + "\n").unwrap();
    }

    /// A sealed session of three records (start, invoke, seal).
    fn sealed_session(dir: &Arc<AuditDir>) -> PathBuf {
        let s = dir.start(start_info()).unwrap();
        invoke(&s, "fs_read", json!({ "path": "/p/a.rs" }));
        s.set_end_reason("disconnect");
        s.seal(0);
        s.path.clone()
    }

    #[test]
    fn a_session_chains_its_records_and_verifies() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = AuditDir::new(tmp.path());
        let path = sealed_session(&dir);
        let lines = lines(&path);
        assert_eq!(lines.len(), 3);
        let seal: Value = serde_json::from_str(&lines[2]).unwrap();
        assert_eq!(seal["prev"], sha256_hex(lines[1].as_bytes()));
        assert_eq!(
            (seal["kind"].as_str(), seal["reason"].as_str(), seal["records"].as_u64()),
            (Some("seal"), Some("disconnect"), Some(2))
        );
        let first: Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!((first["prev"].as_str(), first["session"].as_u64()), (Some(ZERO), Some(1)));
        let report = verify_file(&path, false);
        assert!(report.ok && report.sealed && report.records == 3, "{report:?}");
        assert_eq!(utc_stamp(1_796_206_500), "20261202T101500Z");
        assert!(path.file_name().unwrap().to_str().unwrap().starts_with("000001-"));
    }

    #[test]
    fn writes_after_the_seal_are_dropped_and_sealing_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = AuditDir::new(tmp.path());
        let s = dir.start(start_info()).unwrap();
        s.seal(0);
        s.seal(0);
        invoke(&s, "fs_read", json!({}));
        assert_eq!(lines(&s.path).len(), 2);
        assert!(verify_file(&s.path, false).ok);
    }

    #[test]
    fn dropping_a_session_seals_it_with_the_stored_reason() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = AuditDir::new(tmp.path());
        let s = dir.start(start_info()).unwrap();
        let path = s.path.clone();
        s.set_end_reason("lost");
        s.set_end_reason("disconnect");
        drop(s);
        let last: Value = serde_json::from_str(lines(&path).last().unwrap()).unwrap();
        assert_eq!(last["reason"], "lost");
    }

    fn problem(path: &Path) -> String {
        let report = verify_file(path, false);
        assert!(!report.ok, "{report:?}");
        report.problem.unwrap()
    }

    #[test]
    fn verify_detects_an_edit_a_removed_record_a_cut_tail_and_a_late_record() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = AuditDir::new(tmp.path());
        let s = dir.start(start_info()).unwrap();
        for i in 0..3 {
            invoke(&s, "fs_read", json!({ "path": format!("/p/{i}") }));
        }
        s.seal(0);
        let good = lines(&s.path);
        let edit = tmp.path().join("edit.jsonl");

        let mut l = good.clone();
        l[2] = l[2].replace("/p/1", "/p/9");
        write_lines(&edit, &l);
        assert!(problem(&edit).starts_with("line 4: the chain breaks"));

        let mut l = good.clone();
        l.remove(2);
        write_lines(&edit, &l);
        assert!(problem(&edit).starts_with("line 3: seq 3, expected 2"), "{}", problem(&edit));

        write_lines(&edit, &good[..good.len() - 1]);
        assert!(problem(&edit).starts_with("not sealed"));
        assert!(verify_file(&edit, true).ok);

        let mut l = good.clone();
        l.push(good[1].clone());
        write_lines(&edit, &l);
        assert!(problem(&edit).contains("after the seal"));

        std::fs::write(&edit, good.join("\n")).unwrap();
        assert!(problem(&edit).contains("incomplete"));

        let mut l = good.clone();
        l[0] = l[0].replace("start", "stars");
        write_lines(&edit, &l);
        assert!(problem(&edit).starts_with("line 1"));
    }

    #[test]
    fn a_deleted_middle_or_newest_session_is_found() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = AuditDir::new(tmp.path());
        let paths: Vec<_> = (0..3).map(|_| sealed_session(&dir)).collect();
        assert!(verify_dir(&dir).iter().all(|r| r.ok));
        std::fs::remove_file(&paths[1]).unwrap();
        let reports = verify_dir(&dir);
        assert!(reports.iter().any(|r| r.session == 2 && r.problem.as_deref() == Some("session 000002 is missing")));

        let tmp = tempfile::tempdir().unwrap();
        let dir = AuditDir::new(tmp.path());
        let only = sealed_session(&dir);
        std::fs::remove_file(only).unwrap();
        sealed_session(&dir);
        let reports = verify_dir(&dir);
        assert!(reports.iter().any(|r| r.session == 1 && !r.ok), "{reports:?}");
    }

    #[test]
    fn a_session_links_to_the_sealed_one_before_it_and_a_rewritten_one_is_found() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = AuditDir::new(tmp.path());
        let first = sealed_session(&dir);
        let second = sealed_session(&dir);
        let start: Value = serde_json::from_str(&lines(&second)[0]).unwrap();
        assert_eq!(start["after"]["session"], 1);
        assert_eq!(start["after"]["seal"], sha256_hex(lines(&first).last().unwrap().as_bytes()));
        let again = AuditDir::new(tmp.path());
        let third = sealed_session(&again);
        let start: Value = serde_json::from_str(&lines(&third)[0]).unwrap();
        assert_eq!((start["session"].as_u64(), start["after"]["session"].as_u64()), (Some(3), Some(2)));
        let mut l = lines(&first);
        l[1] = l[1].replace("a.rs", "b.rs");
        write_lines(&first, &l);
        assert!(verify_dir(&dir).iter().any(|r| r.session == 1 && !r.ok));
    }

    /// Strings no record may contain.
    const SECRETS: [&str; 6] = ["S3CRET", "hunter2", "ghp_TOKEN", "AKIAKEY", "SELECT secret", "typed-text"];

    fn assert_clean(cmd: &str, args: Value) -> (Vec<String>, Map<String, Value>) {
        let (paths, ids) = redact(cmd, &args);
        let out = serde_json::to_string(&(&paths, &ids)).unwrap();
        for s in SECRETS {
            assert!(!out.contains(s), "{cmd}: {s} in {out}");
        }
        (paths, ids)
    }

    #[test]
    fn real_command_shapes_keep_paths_and_ids_and_no_secrets() {
        let (paths, ids) = assert_clean(
            "doc_edit",
            json!({ "doc": 7, "baseVersion": 3, "changes": { "changes": [[0, "typed-text"]] } }),
        );
        assert!(paths.is_empty());
        assert_eq!(ids["doc"], 7);
        let (paths, _) =
            assert_clean("fs_write", json!({ "path": "/p/a.rs", "content": "S3CRET", "contents": "S3CRET" }));
        assert_eq!(paths, ["/p/a.rs"]);
        let (paths, _) = assert_clean("fs_rename", json!({ "from": "/p/a", "to": "/p/b" }));
        assert_eq!(paths, ["/p/a", "/p/b"]);
        let (_, ids) = assert_clean("vcs_commit", json!({ "message": "S3CRET", "branch": "main", "paths": ["/p/x"] }));
        assert_eq!(ids["branch"], "main");
        let (paths, ids) = assert_clean(
            "vcs_clone",
            json!({ "url": "https://u:ghp_TOKEN@h/r.git", "dest": "/p/r", "token": "ghp_TOKEN" }),
        );
        assert_eq!((paths, ids.len()), (vec!["/p/r".to_owned()], 0));
        let (paths, _) = assert_clean(
            "term_spawn",
            json!({ "cwd": "/p", "env": { "AWS": "AKIAKEY" }, "command": "echo S3CRET", "args": ["S3CRET"] }),
        );
        assert_eq!(paths, ["/p"]);
        assert_clean("term_write", json!({ "terminal": 1, "data": "hunter2\n", "path": "/p" }));
        let (paths, ids) = assert_clean(
            "run_start",
            json!({ "config": { "name": "app", "cwd": "/p/app", "env": { "K": "S3CRET" }, "args": ["hunter2"] }, "run": 4 }),
        );
        assert_eq!(
            (paths, ids["name"].clone(), ids["run"].clone()),
            (vec!["/p/app".to_owned()], json!("app"), json!(4))
        );
        assert_clean("db_execute", json!({ "id": "c1", "sql": "SELECT secret", "password": "hunter2" }));
        assert_clean(
            "http_execute",
            json!({ "url": "https://h/", "headers": { "Authorization": "S3CRET" }, "path": "/p/r.http" }),
        );
        let (paths, ids) =
            assert_clean("settings_set", json!({ "scope": "global", "key": "theme", "value": "S3CRET" }));
        assert_eq!((paths.len(), ids.len(), ids["key"].clone()), (0, 1, json!("theme")));
        assert_clean("agent_set_env", json!({ "task": "t", "env": { "A": "S3CRET" } }));
        assert_clean("ssh_set_secret", json!({ "id": "box", "secret": "S3CRET", "password": "hunter2" }));
    }

    #[test]
    fn every_secret_key_is_dropped_at_every_container_depth() {
        let secret_keys = [
            "password",
            "passphrase",
            "secret",
            "token",
            "key",
            "apiKey",
            "auth",
            "authorization",
            "headers",
            "cookie",
            "env",
            "environment",
            "url",
            "uri",
            "command",
            "commandLine",
            "args",
            "text",
            "content",
            "contents",
            "data",
            "changes",
            "value",
            "message",
            "body",
            "query",
            "sql",
            "patch",
            "input",
            "stdin",
        ];
        for key in secret_keys {
            for depth in 0..=4 {
                let mut args = json!({ key: "S3CRET", "path": "/p/ok", "id": "i" });
                for container in ["request", "options", "config", "spec"].iter().take(depth) {
                    args = json!({ *container: args });
                }
                let (paths, ids) = assert_clean("any", args);
                let kept = if depth <= 3 { (vec!["/p/ok".to_owned()], 1) } else { (vec![], 0) };
                assert_eq!((paths, ids.len()), kept, "{key} at depth {depth}");
            }
        }
    }

    #[test]
    fn values_that_could_be_urls_or_remote_locations_are_dropped() {
        let (paths, ids) = redact(
            "x",
            &json!({
                "path": "https://u:S3CRET@h/p",
                "paths": ["ssh://h/p", "user@host:path", "/ok", "a\u{7}b", "/p/with@at:colon"],
                "id": "http://u:S3CRET@h",
                "name": "ctl\nchar",
                "branch": "x".repeat(129),
                "port": 8080,
                "kind": true,
                "scope": { "a": "b" },
            }),
        );
        assert_eq!(paths, ["/ok", "/p/with@at:colon"]);
        assert_eq!(Value::Object(ids), json!({ "port": 8080, "kind": true }));
    }

    #[test]
    fn long_and_many_paths_are_capped() {
        let many: Vec<_> = (0..70).map(|i| format!("/p/{i}")).collect();
        let (paths, _) = redact("x", &json!({ "paths": many, "file": "a".repeat(2000) }));
        assert_eq!(paths.len(), MAX_PATHS + 1);
        assert_eq!(paths.last().unwrap(), "…+7");
        let (paths, _) = redact("x", &json!({ "file": "a".repeat(2000) }));
        assert_eq!(paths[0].chars().count(), MAX_PATH_CHARS + 1);
        assert!(paths[0].ends_with('…'));
    }

    #[test]
    fn document_commands_get_the_path_of_their_document() {
        let tmp = tempfile::tempdir().unwrap();
        let s = AuditDir::new(tmp.path()).start(start_info()).unwrap();
        s.record_invoke(
            "doc_open",
            "always",
            &json!({ "path": "/p/a.rs" }),
            Ok(&json!({ "id": 5, "path": "/p/a.rs" })),
            1,
        );
        invoke(&s, "doc_edit", json!({ "doc": 5, "baseVersion": 0 }));
        invoke(&s, "doc_edit", json!({ "doc": 6 }));
        let l = lines(&s.path);
        let edit: Value = serde_json::from_str(&l[2]).unwrap();
        assert_eq!((edit["paths"].clone(), edit["ids"]["doc"].clone()), (json!(["/p/a.rs"]), json!(5)));
        let unknown: Value = serde_json::from_str(&l[3]).unwrap();
        assert!(unknown.get("paths").is_none());
    }

    #[test]
    fn a_failed_call_records_the_error_kind_only() {
        let tmp = tempfile::tempdir().unwrap();
        let s = AuditDir::new(tmp.path()).start(start_info()).unwrap();
        s.record_invoke("fs_read", "trusted", &json!({ "path": "/p/a" }), Err("notFound"), 2);
        let r: Value = serde_json::from_str(&lines(&s.path)[1]).unwrap();
        assert_eq!((r["ok"].clone(), r["error"].clone()), (json!(false), json!("notFound")));
    }

    #[test]
    fn nothing_is_created_until_a_session_starts() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = AuditDir::new(tmp.path());
        dir.prune();
        assert!(list_sessions(&dir).is_empty() && verify_dir(&dir).is_empty() && read_records(&dir, 1).is_empty());
        assert!(!dir.path().exists());
    }

    #[test]
    fn retention_keeps_the_newest_young_unrelated_and_open_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = AuditDir::new(tmp.path());
        std::fs::create_dir(dir.path()).unwrap();
        let old = SystemTime::now() - Duration::from_secs(40 * 24 * 3600);
        let make = |n: u32, age: Option<SystemTime>| {
            let path = dir.path().join(format!("{n:06}-20260101T000000Z.jsonl"));
            std::fs::write(&path, [b'x'; 100]).unwrap();
            if let Some(t) = age {
                File::options().write(true).open(&path).unwrap().set_modified(t).unwrap();
            }
            path
        };
        let files: Vec<_> = (1..=10).map(|n| make(n, (n != 5).then_some(old))).collect();
        let other = dir.path().join("notes.jsonl");
        std::fs::write(&other, [b'x'; 5000]).unwrap();
        let odd = dir.path().join("000012-bad.jsonl");
        std::fs::write(&odd, "x").unwrap();
        dir.state.lock().open.insert(1, Weak::new());
        dir.prune_by(300, 3, Duration::from_secs(30 * 24 * 3600));
        let alive: Vec<_> = files.iter().map(|p| p.exists()).collect();
        // Over the cap: oldest first, but 1 is open, 5 is young and 8, 9, 10 are the newest three.
        assert_eq!(alive, [true, false, false, false, true, false, false, true, true, true]);
        assert!(other.exists() && odd.exists());
    }

    #[test]
    fn a_failed_create_does_not_use_up_a_number() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = AuditDir::new(tmp.path());
        sealed_session(&dir);
        let mut blocked = std::fs::metadata(dir.path()).unwrap().permissions();
        blocked.set_readonly(true);
        std::fs::set_permissions(dir.path(), blocked.clone()).unwrap();
        let denied = dir.start(start_info());
        #[allow(clippy::permissions_set_readonly_false)]
        blocked.set_readonly(false);
        std::fs::set_permissions(dir.path(), blocked).unwrap();
        // Root ignores the permission: then there is nothing to check.
        if denied.is_err() {
            assert_eq!(dir.state.lock().next, Some(2));
            assert!(verify_dir(&dir).iter().all(|r| r.ok));
            let s = dir.start(start_info()).unwrap();
            assert_eq!(s.number, 2);
        }
    }

    #[test]
    fn an_occupied_number_is_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = AuditDir::new(tmp.path());
        sealed_session(&dir);
        dir.state.lock().next = Some(1);
        let s = dir.start(start_info()).unwrap();
        assert_eq!(s.number, 2);
    }

    #[test]
    fn a_write_error_stops_the_session_and_is_reported_as_such() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = AuditDir::new(tmp.path());
        let s = dir.start(start_info()).unwrap();
        s.writer.lock().as_mut().unwrap().file = File::open(&s.path).unwrap();
        invoke(&s, "fs_read", json!({}));
        assert!(s.writer.lock().is_none());
        let reports = verify_dir(&dir);
        assert!(reports[0].problem.as_deref().unwrap().starts_with("writing stopped: "), "{reports:?}");
        s.seal(0);
        assert!(dir.state.lock().open.is_empty());
        assert_eq!(dir.state.lock().last_sealed.as_ref().map(|a| a.session), None);
    }

    #[test]
    fn host_strings_are_bounded_and_host_records_have_a_budget() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = AuditDir::new(tmp.path());
        let s = dir.start(Start { server: "x".repeat(500), os: "https://u:p@h".into(), ..start_info() }).unwrap();
        let secret = |plugin: &str| {
            Body::Secret(Secret { op: "read".into(), plugin: plugin.into(), name: Some("n\n".into()), granted: true })
        };
        s.append_host(secret(&"p".repeat(1000)));
        let l = lines(&s.path);
        let start: Value = serde_json::from_str(&l[0]).unwrap();
        assert_eq!((start["server"].as_str().unwrap().chars().count(), start["os"].clone()), (129, json!("?")));
        let rec: Value = serde_json::from_str(&l[1]).unwrap();
        assert_eq!((rec["plugin"].as_str().unwrap().chars().count(), rec["name"].clone()), (129, json!("?")));
        let extra = MAX_HOST_BYTES / 100 + 5;
        for _ in 0..extra {
            s.append_host(secret("p"));
        }
        s.seal(0);
        let l = lines(&s.path);
        let seal: Value = serde_json::from_str(l.last().unwrap()).unwrap();
        let dropped = seal["dropped"].as_u64().unwrap();
        assert!(dropped > 0 && (l.len() as u64) + dropped > extra, "{dropped}");
        assert!(verify_file(&s.path, false).ok);
    }

    #[test]
    fn deleting_the_newest_file_before_a_restart_is_not_detected() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = AuditDir::new(tmp.path());
        sealed_session(&dir);
        let newest = sealed_session(&dir);
        std::fs::remove_file(newest).unwrap();
        let restarted = AuditDir::new(tmp.path());
        let s = restarted.start(start_info()).unwrap();
        assert_eq!(s.number, 2);
        s.seal(0);
        assert!(verify_dir(&restarted).iter().all(|r| r.ok));
    }

    #[test]
    fn exit_seals_open_sessions_with_calls_in_flight() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = AuditDir::new(tmp.path());
        let s = dir.start(start_info()).unwrap();
        let _call = s.begin_call();
        dir.seal_open();
        let last: Value = serde_json::from_str(lines(&s.path).last().unwrap()).unwrap();
        assert_eq!((last["reason"].clone(), last["pending"].clone()), (json!("exit"), json!(1)));
        assert!(verify_dir(&dir).iter().all(|r| r.ok));
    }

    #[test]
    fn sessions_listed_and_records_read() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = AuditDir::new(tmp.path());
        sealed_session(&dir);
        let open = dir.start(start_info()).unwrap();
        let list = list_sessions(&dir);
        assert_eq!(
            (list.len(), list[0].sealed, list[0].records, list[1].open, list[1].host.as_str()),
            (2, true, 3, true, "u@h:22")
        );
        assert_eq!(read_records(&dir, 1).len(), 3);
        assert!(verify_dir(&dir).iter().all(|r| r.ok));
        drop(open);
    }

    #[test]
    #[ignore = "micro-benchmark: cargo test -p ide-remote --release audit::tests::bench -- --ignored --nocapture"]
    fn bench_redact_and_append() {
        let tmp = tempfile::tempdir().unwrap();
        let s = AuditDir::new(tmp.path()).start(start_info()).unwrap();
        let args = json!({ "doc": 7, "baseVersion": 3, "changes": { "changes": [[0, "abc"], [5, 2]] } });
        let n = 20_000u32;
        let t = std::time::Instant::now();
        for _ in 0..n {
            s.record_invoke("doc_edit", "trusted", &args, Ok(&json!(4)), 1);
        }
        println!("redact+append: {} ns per record", t.elapsed().as_nanos() / u128::from(n));
    }
}
