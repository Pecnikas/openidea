//! Events a server reports to the desktop that audits the session (`audit_subscribe`). Crates that
//! start terminals, runs and tools call [`emit`]; with no sink installed the event is never built.

use serde::{Deserialize, Serialize};
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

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
    /// Set when a run has two processes under one id: the Go build, then the program it built.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<RunStage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunStage {
    Build,
    Run,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpAudit {
    pub tool: String,
    pub client: String,
    pub ok: bool,
    /// The error kind only, never its message; no arguments are recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<McpError>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum McpError {
    UnknownTool,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Decision {
    Allowed,
    Blocked,
    Asked,
    AnsweredYes,
    AnsweredNo,
    /// Stopped or cancelled before an answer.
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Decider {
    Policy,
    User,
    /// Answered by the task's bypass-approvals mode.
    Bypass,
    /// Cancelled by the IDE (a failure, a network timeout, shutdown), not by anybody answering.
    System,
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
/// Counts the installs of a sink, so an event that began under one subscription is not delivered to the next.
static GENERATION: AtomicU64 = AtomicU64::new(0);
static SINK: RwLock<Option<Sink>> = RwLock::new(None);

pub fn set_sink(sink: Option<Sink>) {
    let mut slot = SINK.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    ENABLED.store(sink.is_some(), Ordering::Relaxed);
    GENERATION.fetch_add(1, Ordering::Relaxed);
    *slot = sink;
}

/// Whether anybody listens; callers of hot paths check it before gathering anything for an event.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// The subscription now listening, to pass to [`emit_to`] when the event ends; `None` when nobody listens.
pub fn subscription() -> Option<u64> {
    enabled().then(|| GENERATION.load(Ordering::Relaxed))
}

/// Reports an event; `build` does not run when nobody listens.
pub fn emit(build: impl FnOnce() -> HostAuditEvent) {
    if enabled() {
        deliver(None, build);
    }
}

/// [`emit`] for an event that began under `subscription`: nothing is delivered to a later one.
pub fn emit_to(subscription: Option<u64>, build: impl FnOnce() -> HostAuditEvent) {
    if subscription.is_some() {
        deliver(subscription, build);
    }
}

fn deliver(only: Option<u64>, build: impl FnOnce() -> HostAuditEvent) {
    let slot = SINK.read().unwrap_or_else(std::sync::PoisonError::into_inner);
    if only.is_none_or(|g| g == GENERATION.load(Ordering::Relaxed))
        && let Some(sink) = slot.as_ref()
    {
        sink(build());
    }
}

/// Splits a command line into words: whitespace, `'…'` and `"…"` quoting and, on Unix, backslash escapes.
fn split_words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut quote: Option<char> = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some('"') if cfg!(unix) && c == '\\' && chars.peek().is_some_and(|n| "\"\\$`".contains(*n)) => {
                cur.extend(chars.next());
            }
            Some(_) => cur.push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                has = true;
            }
            None if cfg!(unix) && c == '\\' && chars.peek().is_some() => {
                cur.extend(chars.next());
                has = true;
            }
            None if c.is_whitespace() => {
                if has || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                has = false;
            }
            None => cur.push(c),
        }
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// [`redact_command_line`] of a command string: only its first line is kept (` …` marks the cut, so
/// heredoc bodies and scripts are never recorded), split into words the way a shell would.
pub fn redact_command_string(command: &str) -> Vec<String> {
    let command = command.trim();
    let first = command.lines().next().unwrap_or_default();
    let words = split_words(first);
    let Some((program, args)) = words.split_first() else { return Vec::new() };
    let mut out = redact_command_line(program, args);
    if first.len() < command.len() {
        out.push("…".to_owned());
    }
    out
}

const MASK: &str = "***";

fn option_name(name: &str) -> bool {
    let body = name.strip_prefix("--").or_else(|| name.strip_prefix('-').filter(|b| b.len() == 1));
    body.is_some_and(|b| b.len() <= 64 && b.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
}

fn path_like(arg: &str) -> bool {
    let chars = arg.len() <= 256 && arg.chars().all(|c| c.is_ascii_alphanumeric() || "._/~+-".contains(c));
    let extension = arg
        .rsplit_once('.')
        .is_some_and(|(_, e)| (1..=5).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphabetic()));
    chars && !arg.starts_with('-') && (arg.contains('/') || extension)
}

/// The command line `program args…` for the record, program first. Deny by default: the program's
/// basename, option names (`-x`, `--name`; their `=value` becomes `=***`, a longer short option like
/// `-pSECRET` keeps only `-p`) and path-like arguments stay, every other argument is `***`.
/// Environment and stdin are never part of it.
pub fn redact_command_line(program: &str, args: &[String]) -> Vec<String> {
    let base = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let base_ok =
        !base.is_empty() && base.len() <= 64 && base.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c));
    let mut out = vec![if base_ok { base.to_owned() } else { MASK.to_owned() }];
    out.extend(args.iter().map(|arg| {
        if arg == "--" || arg == "-" {
            return arg.clone();
        }
        if arg.starts_with('-') {
            let (name, value) = arg.split_once('=').map_or((arg.as_str(), false), |(n, _)| (n, true));
            return match (option_name(name), value) {
                (true, true) => format!("{name}={MASK}"),
                (true, false) => name.to_owned(),
                (false, _) if !name.starts_with("--") && name.len() > 2 && name.is_char_boundary(2) => {
                    format!("{}{MASK}", &name[..2])
                }
                _ => MASK.to_owned(),
            };
        }
        if path_like(arg) { arg.clone() } else { MASK.to_owned() }
    }));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(program: &str, args: &[&str]) -> Vec<String> {
        redact_command_line(program, &args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn command_lines_keep_only_programs_options_and_paths() {
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ4In0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
        let cases: &[(&str, &[&str], &[&str])] = &[
            ("curl", &["--user", "alice:pw", "https://h/x?token=t"], &["curl", "--user", "***", "***"]),
            ("curl", &["-H", "Authorization: Bearer abc"], &["curl", "-H", "***"]),
            ("mysql", &["-pabc=def"], &["mysql", "-p***"]),
            ("mysql", &["-pSECRET", "db"], &["mysql", "-p***", "***"]),
            ("docker", &["run", "--env", "DOCKER_CONTEXT=secret", "img"], &["docker", "***", "--env", "***", "***"]),
            ("sh", &["-c", "echo $SECRET > f"], &["sh", "-c", "***"]),
            ("python3", &["main.py", "--port", "8080"], &["python3", "main.py", "--port", "***"]),
            (
                "cargo",
                &["run", "--release", "--", "--api-key", "k"],
                &["cargo", "***", "--release", "--", "--api-key", "***"],
            ),
            ("./gradlew", &[":app:run"], &["gradlew", "***"]),
            ("tool", &[jwt, "--token=SECRET"], &["tool", "***", "--token=***"]),
            ("/usr/bin/gcc", &["-o", "out/a.o", "src/a.c", "-pthread"], &["gcc", "-o", "out/a.o", "src/a.c", "-p***"]),
            ("AWS_KEY=SECRET", &["cmd"], &["***", "***"]),
            ("C:\\tools\\go.exe", &["build", "./..."], &["go.exe", "***", "./..."]),
        ];
        for (program, args, want) in cases {
            let got = line(program, args);
            assert_eq!(&got, want, "{program} {args:?}");
            assert!(!got.join(" ").contains("SECRET") && !got.join(" ").contains("eyJ"));
        }
    }

    #[test]
    fn command_strings_are_split_like_a_shell_and_cut_at_the_first_line() {
        let cases: &[(&str, &[&str])] = &[
            (r#"curl -H "Authorization: Bearer abc123" https://h"#, &["curl", "-H", "***", "***"]),
            ("ssh -p 22 host", &["ssh", "-p", "***", "***"]),
            ("cat <<EOF\nTOKEN=abc\nEOF", &["cat", "***", "…"]),
            ("echo a\n", &["echo", "***"]),
            ("  ", &[]),
        ];
        for (command, want) in cases {
            assert_eq!(&redact_command_string(command), want, "{command:?}");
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
    fn a_long_event_goes_only_to_the_subscription_it_began_under() {
        let event = || {
            HostAuditEvent::Plugin(PluginAudit {
                action: PluginAction::ProcessStarted,
                plugin: "p".into(),
                program: "x".into(),
            })
        };
        let seen = std::sync::Arc::new(std::sync::Mutex::new(0));
        let counter = |seen: &std::sync::Arc<std::sync::Mutex<i32>>| {
            let seen = seen.clone();
            set_sink(Some(Box::new(move |_| *seen.lock().unwrap() += 1)));
        };
        counter(&seen);
        let began = subscription();
        emit_to(began, event);
        counter(&seen);
        emit_to(began, || unreachable!("delivered to the next subscription"));
        set_sink(None);
        assert_eq!((*seen.lock().unwrap(), subscription()), (1, None));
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
