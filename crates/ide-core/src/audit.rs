//! Events a server reports to the desktop that audits the session (`audit_subscribe`). Crates that
//! start terminals, runs and tools call [`emit`]; with no sink installed the event is never built.

use serde::{Deserialize, Serialize};
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Actor {
    User,
    Agent,
    Plugin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    Opened,
    Exited,
    Started,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalAudit {
    pub action: Phase,
    pub terminal: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<i32>,
    /// Who opened it; absent on exit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<Actor>,
}

/// A run or a debug launch. `program` and `args` (redacted) only on start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunAudit {
    pub action: Phase,
    /// Absent for a debug adapter, which has no run id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<i32>,
    #[serde(default)]
    pub debug: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpAudit {
    pub tool: String,
    pub client: String,
    pub ok: bool,
    /// The error kind only, never its message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Decision {
    Allowed,
    Blocked,
    Asked,
    AnsweredYes,
    AnsweredNo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Decider {
    Policy,
    User,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalAudit {
    pub tool: String,
    /// The command line, redacted by [`redact_command_line`]; empty for a tool without one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    pub decision: Decision,
    pub by: Decider,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginAudit {
    pub action: PluginAction,
    pub plugin: String,
    pub program: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PluginAction {
    ProcessStarted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum HostAuditEvent {
    Terminal(TerminalAudit),
    Run(RunAudit),
    Mcp(McpAudit),
    Approval(ApprovalAudit),
    Plugin(PluginAudit),
}

pub type Sink = Box<dyn Fn(HostAuditEvent) + Send + Sync>;

static ENABLED: AtomicBool = AtomicBool::new(false);
static SINK: RwLock<Option<Sink>> = RwLock::new(None);

pub fn set_sink(sink: Option<Sink>) {
    let mut slot = SINK.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    ENABLED.store(sink.is_some(), Ordering::Relaxed);
    *slot = sink;
}

/// Reports an event; `build` does not run when nobody listens.
pub fn emit(build: impl FnOnce() -> HostAuditEvent) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    if let Some(sink) = SINK.read().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref() {
        sink(build());
    }
}

const SENSITIVE: [&str; 6] = ["pass", "secret", "token", "key", "auth", "cred"];
const MASK: &str = "***";

fn sensitive(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    SENSITIVE.iter().any(|s| name.contains(s))
}

/// `scheme://user:pass@host` → `scheme://***@host`, anywhere in `s`.
fn mask_userinfo(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let end = tail.find(['/', '?', '#']).unwrap_or(tail.len());
        match tail[..end].rfind('@') {
            Some(at) => {
                out.push_str(MASK);
                rest = &tail[at..];
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

fn is_header_flag(arg: &str) -> bool {
    arg == "-H" || arg == "--header"
}

fn mask_header(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    if !["authorization", "token", "cookie"].iter().any(|k| lower.contains(k)) {
        return value.to_owned();
    }
    value.split_once(':').map_or_else(|| MASK.to_owned(), |(name, _)| format!("{name}: {MASK}"))
}

/// The command line `program args…` with secrets masked, program first. Best effort: values after
/// `--password`-like flags (and `-p`), `NAME=value` and `--flag=value` with a secret-looking name,
/// credential headers after `-H`/`--header`, and URL userinfo. Environment and stdin are never part of it.
pub fn redact_command_line(program: &str, args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len() + 1);
    let mut mask_next = false;
    let mut header_next = false;
    for arg in std::iter::once(program).chain(args.iter().map(String::as_str)) {
        let masked = if std::mem::take(&mut mask_next) {
            MASK.to_owned()
        } else if std::mem::take(&mut header_next) {
            mask_header(arg)
        } else if let Some((name, value)) = arg.split_once('=')
            && !name.is_empty()
            && !name.contains(char::is_whitespace)
        {
            let flag = name.trim_start_matches('-');
            if sensitive(flag) {
                format!("{name}={MASK}")
            } else if is_header_flag(name) {
                format!("{name}={}", mask_header(value))
            } else {
                mask_userinfo(arg)
            }
        } else if let Some(flag) = arg.strip_prefix('-') {
            let flag = flag.trim_start_matches('-');
            if arg == "-p" || (arg.starts_with("--") && sensitive(flag)) {
                mask_next = true;
            } else if is_header_flag(arg) {
                header_next = true;
            }
            if arg.len() > 2 && arg.starts_with("-p") && !arg.starts_with("--") {
                "-p***".to_owned()
            } else {
                arg.to_owned()
            }
        } else {
            mask_userinfo(arg)
        };
        out.push(masked);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(program: &str, args: &[&str]) -> Vec<String> {
        redact_command_line(program, &args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn secrets_in_command_lines_are_masked() {
        let cases: &[(&str, &[&str], &[&str])] = &[
            ("mysql", &["-pSECRET", "db"], &["mysql", "-p***", "db"]),
            ("mysql", &["-p", "SECRET", "db"], &["mysql", "-p", "***", "db"]),
            (
                "tool",
                &["--token=SECRET", "--password", "SECRET", "x"],
                &["tool", "--token=***", "--password", "***", "x"],
            ),
            ("tool", &["--api-key", "SECRET"], &["tool", "--api-key", "***"]),
            ("AWS_SECRET_ACCESS_KEY=SECRET", &["cmd"], &["AWS_SECRET_ACCESS_KEY=***", "cmd"]),
            ("env", &["DB_PASS=SECRET", "HOME=/h", "cmd"], &["env", "DB_PASS=***", "HOME=/h", "cmd"]),
            ("git", &["clone", "https://u:SECRET@host/r.git"], &["git", "clone", "https://***@host/r.git"]),
            ("git", &["--url=https://u:SECRET@host"], &["git", "--url=https://***@host"]),
            (
                "curl",
                &["-H", "Authorization: Bearer SECRET", "-H", "Accept: x", "--header", "Cookie: a=SECRET"],
                &["curl", "-H", "Authorization: ***", "-H", "Accept: x", "--header", "Cookie: ***"],
            ),
            ("curl", &["--header=X-Token: SECRET"], &["curl", "--header=X-Token: ***"]),
            ("cargo", &["build", "--release", "--target-dir=/t"], &["cargo", "build", "--release", "--target-dir=/t"]),
            ("a", &["https://host/p@x"], &["a", "https://host/p@x"]),
        ];
        for (program, args, want) in cases {
            let got = line(program, args);
            assert_eq!(&got, want, "{program} {args:?}");
            assert!(!got.join(" ").replace("AWS_SECRET_ACCESS_KEY", "").contains("SECRET"));
        }
    }

    #[test]
    fn emit_builds_nothing_without_a_sink_and_delivers_with_one() {
        let event = || {
            HostAuditEvent::Plugin(PluginAudit {
                action: PluginAction::ProcessStarted,
                plugin: "p".into(),
                program: "x".into(),
            })
        };
        set_sink(None);
        emit(|| unreachable!("the event is built without a sink"));
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        set_sink(Some(Box::new(move |e| sink.lock().unwrap().push(e))));
        emit(event);
        set_sink(None);
        emit(|| unreachable!());
        assert_eq!(*seen.lock().unwrap(), vec![event()]);
    }

    #[test]
    fn events_use_camel_case_and_a_kind_tag() {
        let json = serde_json::to_value(HostAuditEvent::Approval(ApprovalAudit {
            tool: "bash".into(),
            command: vec![],
            decision: Decision::AnsweredYes,
            by: Decider::User,
        }))
        .unwrap();
        assert_eq!(json, serde_json::json!({"kind":"approval","tool":"bash","decision":"answeredYes","by":"user"}));
        assert!(serde_json::from_str::<HostAuditEvent>(r#"{"kind":"nope"}"#).is_err());
    }
}
