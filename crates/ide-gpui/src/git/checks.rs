//! The "GitHub Commit Checks" column: the state of the check rollup of a commit, read through `gh api graphql`
//! (gh's own login, as the web version does) for the commits of a github.com remote.

use ide_core::IdeResult;
use ide_vcs::Remote;
use serde_json::Value;
use std::sync::Arc;

/// Posts a GraphQL body; the production sender is `gh api`, tests put a local server in its place.
pub type Sender = Arc<dyn Fn(String) -> IdeResult<String> + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Check {
    Success,
    Failure,
    Pending,
}

impl Check {
    fn parse(state: &str) -> Option<Self> {
        Some(match state {
            "SUCCESS" => Self::Success,
            "FAILURE" | "ERROR" => Self::Failure,
            "PENDING" | "EXPECTED" | "IN_PROGRESS" | "QUEUED" => Self::Pending,
            _ => return None,
        })
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "test-error",
            Self::Pending => "test-pending",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Success => "Checks passed",
            Self::Failure => "Checks failed",
            Self::Pending => "Checks in progress…",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Pending => "pending",
        }
    }
}

/// `owner/name` of a github.com remote URL (https, `git@github.com:` or ssh form).
fn github_path(url: &str) -> Option<&str> {
    if let Some(path) = url.strip_prefix("git@github.com:") {
        return Some(path);
    }
    let rest = url.split_once("://")?.1;
    rest.rsplit_once('@').map_or(rest, |(_, host)| host).strip_prefix("github.com/")
}

/// `(owner, name)` of the github.com remotes, `origin` first.
pub fn github_repos(remotes: &[Remote]) -> Vec<(String, String)> {
    let mut found: Vec<(bool, (String, String))> = Vec::new();
    for r in remotes {
        let Some(path) = github_path(r.resolved_url.as_deref().unwrap_or(&r.url)) else { continue };
        let path = path.trim_end_matches('/').trim_end_matches(".git");
        let Some((owner, name)) =
            path.split_once('/').filter(|(o, n)| !o.is_empty() && !n.is_empty() && !n.contains('/'))
        else {
            continue;
        };
        let repo = (owner.to_owned(), name.to_owned());
        if !found.iter().any(|(_, f)| *f == repo) {
            found.push((r.name == "origin", repo));
        }
    }
    found.sort_by_key(|(origin, _)| !origin);
    found.into_iter().map(|(_, r)| r).collect()
}

fn body(repo: &(String, String), ids: &[&String]) -> String {
    let fields: String = (0..ids.len())
        .map(|i| format!("c{i}: object(oid: $oid{i}) {{ ... on Commit {{ statusCheckRollup {{ state }} }} }} "))
        .collect();
    let params: String = (0..ids.len()).map(|i| format!(", $oid{i}: GitObjectID!")).collect();
    let mut variables = serde_json::json!({ "repoOwner": repo.0, "repoName": repo.1 });
    for (i, id) in ids.iter().enumerate() {
        variables[format!("oid{i}")] = Value::String((*id).clone());
    }
    let query = format!(
        "query($repoOwner: String!, $repoName: String!{params}) {{ repository(owner: $repoOwner, name: $repoName) {{ {fields}}} }}"
    );
    serde_json::json!({ "query": query, "variables": variables }).to_string()
}

fn parse(text: &str, n: usize) -> Vec<Option<Check>> {
    let json: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    (0..n)
        .map(|i| {
            let state = json.pointer(&format!("/data/repository/c{i}/statusCheckRollup/state"))?;
            Check::parse(state.as_str()?)
        })
        .collect()
}

/// The check of each of `ids`; the repositories are tried in order and the first answer for a commit counts.
/// Any failure (no login, offline) leaves the commit without one.
pub fn fetch(remotes: &[Remote], ids: &[&String], send: &dyn Fn(String) -> IdeResult<String>) -> Vec<Option<Check>> {
    let mut out = vec![None; ids.len()];
    for repo in github_repos(remotes) {
        let todo: Vec<usize> = (0..ids.len()).filter(|i| out[*i].is_none()).collect();
        if todo.is_empty() {
            break;
        }
        let asked: Vec<&String> = todo.iter().map(|i| ids[*i]).collect();
        let Ok(text) = send(body(&repo, &asked)) else { continue };
        for (i, check) in todo.into_iter().zip(parse(&text, asked.len())) {
            out[i] = check;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(name: &str, url: &str) -> Remote {
        Remote { name: name.into(), url: url.into(), resolved_url: None }
    }

    #[test]
    fn only_github_com_remotes_count_and_origin_comes_first() {
        let remotes = [
            remote("up", "https://github.com/up/w.git"),
            remote("lab", "https://gitlab.com/a/b.git"),
            remote("origin", "git@github.com:me/w.git"),
            remote("ghe", "https://ghe.example.com/a/b"),
            remote("ssh", "ssh://git@github.com/me/w"),
        ];
        assert_eq!(github_repos(&remotes), [("me".into(), "w".into()), ("up".into(), "w".into())]);
    }

    #[test]
    fn states_map_to_three_marks_and_unknown_ones_to_none() {
        let text = r#"{"data":{"repository":{"c0":{"statusCheckRollup":{"state":"SUCCESS"}},
            "c1":{"statusCheckRollup":{"state":"ERROR"}},"c2":{"statusCheckRollup":{"state":"IN_PROGRESS"}},
            "c3":{"statusCheckRollup":null},"c4":null}}}"#;
        use Check::*;
        assert_eq!(parse(text, 6), [Some(Success), Some(Failure), Some(Pending), None, None, None]);
        assert_eq!(parse("nonsense", 1), [None]);
    }
}
