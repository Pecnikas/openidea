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
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalAudit {
    pub tool: String,
    /// The command line, redacted by [`redact_command_string`]; empty for a tool without one.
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
const QUERY_SENSITIVE: [&str; 7] = ["pass", "secret", "token", "key", "auth", "cred", "sig"];
/// Flags whose value (the next word, or after `=`) is a secret.
const SECRET_FLAGS: [&str; 9] =
    ["-u", "--user", "--password", "--pass", "--token", "--secret", "--api-key", "--apikey", "--auth"];
const MASK: &str = "***";

fn has_any(name: &str, words: &[&str]) -> bool {
    let name = name.to_ascii_lowercase();
    words.iter().any(|s| name.contains(s))
}

fn sensitive(name: &str) -> bool {
    has_any(name, &SENSITIVE)
}

fn secret_flag(flag: &str) -> bool {
    SECRET_FLAGS.contains(&flag)
}

/// `scheme://user:pass@host/p?token=x` → `scheme://***@host/p?token=***`, for every URL in `s`.
fn mask_urls(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let url_end = tail.find(char::is_whitespace).unwrap_or(tail.len());
        let (url, after) = tail.split_at(url_end);
        let end = url.find(['/', '?', '#']).unwrap_or(url.len());
        let (authority, path) = url.split_at(end);
        match authority.rfind('@') {
            Some(at) => {
                out.push_str(MASK);
                out.push_str(&authority[at..]);
            }
            None => out.push_str(authority),
        }
        match path.split_once('?') {
            Some((p, query)) => {
                out.push_str(p);
                out.push('?');
                let (query, fragment) = query.split_once('#').map_or((query, None), |(q, f)| (q, Some(f)));
                let masked: Vec<String> = query
                    .split('&')
                    .map(|pair| match pair.split_once('=') {
                        Some((k, _)) if has_any(k, &QUERY_SENSITIVE) => format!("{k}={MASK}"),
                        _ => pair.to_owned(),
                    })
                    .collect();
                out.push_str(&masked.join("&"));
                if let Some(f) = fragment {
                    out.push('#');
                    out.push_str(f);
                }
            }
            None => out.push_str(path),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The value of one header, `Name: value` → `Name: ***`.
fn mask_header(value: &str) -> String {
    value.split_once(':').map_or_else(|| MASK.to_owned(), |(name, _)| format!("{name}: {MASK}"))
}

/// Splits a command line into words: whitespace, `'…'` and `"…"` quoting and, on Unix, backslash escapes.
pub fn split_words(line: &str) -> Vec<String> {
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

/// The command line `program args…` with secrets masked, program first. Best effort: the value of
/// `-u`/`--user`/`--password`/`--token`-like flags, every `-H`/`--header` value, `NAME=value` and
/// `--flag=value` with a secret-looking name, `-pVALUE` of `mysql`/`mariadb`, URL userinfo and
/// secret-looking query values. Environment and stdin are never part of it.
pub fn redact_command_line(program: &str, args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len() + 1);
    let base = program.rsplit(['/', '\\']).next().unwrap_or(program).to_ascii_lowercase();
    let mysql = base.starts_with("mysql") || base.starts_with("mariadb");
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
            && !name.contains("://")
        {
            let flag = name.trim_start_matches('-');
            if sensitive(flag) || (name.starts_with('-') && secret_flag(name)) {
                format!("{name}={MASK}")
            } else if name == "--header" {
                format!("{name}={}", mask_header(value))
            } else {
                mask_urls(arg)
            }
        } else if arg.starts_with('-') {
            if secret_flag(arg) {
                mask_next = true;
            } else if arg == "-H" || arg == "--header" {
                header_next = true;
            }
            if mysql && arg.len() > 2 && arg.starts_with("-p") {
                "-p***".to_owned()
            } else if arg.starts_with("-H") && arg.len() > 2 && arg.contains(':') {
                format!("-H{}", mask_header(&arg[2..]))
            } else {
                mask_urls(arg)
            }
        } else {
            mask_urls(arg)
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
            ("/usr/bin/mariadb", &["-pSECRET"], &["/usr/bin/mariadb", "-p***"]),
            ("mysql", &["-p", "db"], &["mysql", "-p", "db"]),
            ("ssh", &["-p", "22", "host"], &["ssh", "-p", "22", "host"]),
            ("ssh", &["-p2222", "host"], &["ssh", "-p2222", "host"]),
            ("find", &[".", "-print"], &["find", ".", "-print"]),
            ("gcc", &["-pthread", "-pedantic", "-pl"], &["gcc", "-pthread", "-pedantic", "-pl"]),
            (
                "tool",
                &["--token=SECRET", "--password", "SECRET", "x"],
                &["tool", "--token=***", "--password", "***", "x"],
            ),
            ("tool", &["--api-key", "SECRET"], &["tool", "--api-key", "***"]),
            (
                "tool",
                &["--apikey=SECRET", "--auth", "SECRET", "--secret", "SECRET"],
                &["tool", "--apikey=***", "--auth", "***", "--secret", "***"],
            ),
            ("curl", &["-u", "admin:SECRET", "h"], &["curl", "-u", "***", "h"]),
            ("curl", &["--user=admin:SECRET"], &["curl", "--user=***"]),
            ("tool", &["--user", "SECRET", "--pass", "SECRET"], &["tool", "--user", "***", "--pass", "***"]),
            ("AWS_SECRET_ACCESS_KEY=SECRET", &["cmd"], &["AWS_SECRET_ACCESS_KEY=***", "cmd"]),
            ("env", &["DB_PASS=SECRET", "HOME=/h", "cmd"], &["env", "DB_PASS=***", "HOME=/h", "cmd"]),
            ("git", &["clone", "https://u:SECRET@host/r.git"], &["git", "clone", "https://***@host/r.git"]),
            ("git", &["--url=https://u:SECRET@host"], &["git", "--url=https://***@host"]),
            (
                "curl",
                &["https://h/?a=1&token=SECRET&Sig=SECRET&x=y#f", "https://h/keyboard?id=1"],
                &["curl", "https://h/?a=1&token=***&Sig=***&x=y#f", "https://h/keyboard?id=1"],
            ),
            (
                "curl",
                &["-H", "Authorization: Bearer SECRET", "-H", "X-Api-Key: SECRET", "--header", "Accept: x"],
                &["curl", "-H", "Authorization: ***", "-H", "X-Api-Key: ***", "--header", "Accept: ***"],
            ),
            ("curl", &["--header=X-Foo: SECRET", "-HX-Bar: SECRET"], &["curl", "--header=X-Foo: ***", "-HX-Bar: ***"]),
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
    fn command_strings_are_split_like_a_shell_and_cut_at_the_first_line() {
        let cases: &[(&str, &[&str])] = &[
            (r#"curl -H "Authorization: Bearer abc123" https://h"#, &["curl", "-H", "Authorization: ***", "https://h"]),
            ("curl -H 'X-Api-Key: k' x", &["curl", "-H", "X-Api-Key: ***", "x"]),
            ("curl -u admin:pw x", &["curl", "-u", "***", "x"]),
            ("curl 'https://h/?a=1&token=x'", &["curl", "https://h/?a=1&token=***"]),
            ("ssh -p 22 host", &["ssh", "-p", "22", "host"]),
            ("find . -print", &["find", ".", "-print"]),
            ("gcc -pthread a.c", &["gcc", "-pthread", "a.c"]),
            ("mysql -pSECRET db", &["mysql", "-p***", "db"]),
            ("mysql -p'SE CRET' db", &["mysql", "-p***", "db"]),
            ("cat <<EOF\nTOKEN=abc\nEOF", &["cat", "<<EOF", "…"]),
            ("echo a\n", &["echo", "a"]),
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
