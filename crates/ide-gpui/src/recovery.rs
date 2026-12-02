//! Unsaved text on disk while the user works: macOS ends the app without asking on Dock > Quit, logout
//! and shutdown, so what the buffers hold is written ahead of time, one file per dirty document.
//!
//! Every write and delete goes through one writer thread in the order it was asked, so a delete is
//! never overtaken by a write still in flight.

use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashSet;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A document is written this long after the last edit...
pub const QUIET: Duration = Duration::from_millis(1000);
/// ...and at the latest this long after the first edit nobody wrote yet, however long the typing goes on.
pub const BUSY: Duration = Duration::from_millis(4000);

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Entry {
    pub root: PathBuf,
    pub path: PathBuf,
    /// Hash of the disk text the buffer is based on; `None` when that is not known.
    pub base: Option<u64>,
    pub text: String,
    pub pid: u32,
    pub owner: u64,
}

pub struct Found {
    pub file: PathBuf,
    pub entry: Entry,
}

/// FNV-1a: stable across Rust versions, unlike the std hasher.
pub fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3))
}

fn file_name(root: &Path, path: &Path) -> String {
    let key = format!("{}\0{}", root.display(), path.display());
    format!("{:016x}.json", hash(&key))
}

enum Cmd {
    Write(PathBuf, Box<Entry>),
    Delete(PathBuf),
    Sync(Sender<()>),
}

static OWNERS: AtomicU64 = AtomicU64::new(1);
static LIVE: Mutex<Option<HashSet<u64>>> = Mutex::new(None);

pub struct Store {
    dir: PathBuf,
    owner: u64,
    tx: Mutex<Option<Sender<Cmd>>>,
}

impl Store {
    pub fn new(dir: PathBuf) -> Arc<Self> {
        let owner = OWNERS.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut live) = LIVE.lock() {
            live.get_or_insert_default().insert(owner);
        }
        let (tx, rx) = channel();
        let thread_dir = dir.clone();
        std::thread::Builder::new().name("recovery".into()).spawn(move || run(thread_dir, rx)).ok();
        Arc::new(Self { dir, owner, tx: Mutex::new(Some(tx)) })
    }

    fn send(&self, cmd: Cmd) {
        if let Some(tx) = self.tx.lock().ok().and_then(|t| t.clone()) {
            tx.send(cmd).ok();
        }
    }

    pub fn write(&self, root: &Path, path: &Path, base: Option<u64>, text: String) {
        let entry = Entry {
            root: root.to_path_buf(),
            path: path.to_path_buf(),
            base,
            text,
            pid: std::process::id(),
            owner: self.owner,
        };
        self.send(Cmd::Write(self.dir.join(file_name(root, path)), Box::new(entry)));
    }

    pub fn delete(&self, root: &Path, path: &Path) {
        self.send(Cmd::Delete(self.dir.join(file_name(root, path))));
    }

    pub fn remove_file(&self, file: &Path) {
        self.send(Cmd::Delete(file.to_path_buf()));
    }

    /// Waits until everything asked so far is on disk, at most `limit`.
    pub fn sync(&self, limit: Duration) -> bool {
        let (done, wait) = channel();
        self.send(Cmd::Sync(done));
        wait.recv_timeout(limit).is_ok()
    }

    /// Ends this store the way a dying process ends it: its files stay, and are no longer "live".
    pub fn stop(&self) {
        self.sync(Duration::from_secs(5));
        self.tx.lock().ok().and_then(|mut t| t.take());
        if let Ok(mut live) = LIVE.lock() {
            live.get_or_insert_default().remove(&self.owner);
        }
    }

    fn is_live(&self, entry: &Entry) -> bool {
        if entry.pid == std::process::id() {
            return LIVE.lock().ok().and_then(|l| l.as_ref().map(|l| l.contains(&entry.owner))).unwrap_or(false);
        }
        let pid = libc::pid_t::try_from(entry.pid).unwrap_or(0);
        pid > 0
            && (unsafe { libc::kill(pid, 0) } == 0
                || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
    }

    /// The files of `root` that no live editor owns. Damaged ones are skipped.
    pub fn scan(&self, root: &Path) -> Vec<Found> {
        let Ok(dir) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut found = Vec::new();
        for item in dir.flatten() {
            let file = item.path();
            if file.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let entry = std::fs::read(&file)
                .map_err(|e| e.to_string())
                .and_then(|bytes| serde_json::from_slice::<Entry>(&bytes).map_err(|e| e.to_string()));
            match entry {
                Ok(entry) if entry.root == root && !self.is_live(&entry) => found.push(Found { file, entry }),
                Ok(_) => {}
                Err(e) => tracing::warn!("recovery file {} skipped: {e}", file.display()),
            }
        }
        found.sort_by(|a, b| a.entry.path.cmp(&b.entry.path));
        found
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        if let Ok(mut live) = LIVE.lock() {
            live.get_or_insert_default().remove(&self.owner);
        }
    }
}

fn run(dir: PathBuf, rx: Receiver<Cmd>) {
    for cmd in rx {
        match cmd {
            Cmd::Write(file, entry) => {
                if let Err(e) = write_atomic(&dir, &file, &entry) {
                    tracing::warn!("recovery file {}: {e}", file.display());
                }
            }
            Cmd::Delete(file) => {
                if let Err(e) = std::fs::remove_file(&file)
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    tracing::warn!("recovery file {}: {e}", file.display());
                }
            }
            Cmd::Sync(done) => {
                done.send(()).ok();
            }
        }
    }
}

fn write_atomic(dir: &Path, file: &Path, entry: &Entry) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let temp = file.with_extension("tmp");
    let mut out = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temp)?;
    out.write_all(&serde_json::to_vec(entry).map_err(std::io::Error::other)?)?;
    out.sync_all()?;
    std::fs::rename(&temp, file)
}

/// One window's view of the store: it knows the project root its documents belong to.
#[derive(Clone)]
pub struct Recovery {
    store: Arc<Store>,
    root: Rc<RefCell<Option<PathBuf>>>,
}

impl Recovery {
    pub fn new(store: Arc<Store>) -> Self {
        Self { store, root: Rc::default() }
    }

    pub fn set_root(&self, root: Option<PathBuf>) {
        *self.root.borrow_mut() = root;
    }

    pub fn write(&self, path: &Path, base: Option<u64>, text: String) {
        if let Some(root) = self.root.borrow().as_deref() {
            self.store.write(root, path, base, text);
        }
    }

    pub fn delete(&self, path: &Path) {
        if let Some(root) = self.root.borrow().as_deref() {
            self.store.delete(root, path);
        }
    }

    pub fn sync(&self, limit: Duration) -> bool {
        self.store.sync(limit)
    }
}
