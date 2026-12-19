//! Jira Cloud through Atlassian's CLI, `acli`, which the user installs and signs in to: finding
//! it, checking it's signed in, searching tickets and reading one. Plex stores no credentials.
//! No gpui.

use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

/// How long an acli call may take before it counts as hung.
pub const TIMEOUT: Duration = Duration::from_secs(20);

/// Where Atlassian's macOS install docs are.
pub const INSTALL_DOCS: &str = "https://developer.atlassian.com/cloud/acli/guides/install-macos/";

// Homebrew's folders: an app started from the Dock has neither on its PATH.
const FALLBACKS: [&str; 2] = ["/opt/homebrew/bin/acli", "/usr/local/bin/acli"];

const SEARCH_LIMIT: usize = 20;

/// Why acli can't be used (yet).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    NotInstalled,
    NotSignedIn,
    // Anything else: acli's trimmed error.
    Failed(String),
}

/// A ticket in the search results.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub key: String,
    pub summary: String,
    pub status: String,
}

/// A ticket picked for New task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub key: String,
    pub summary: String,
    // In Markdown; empty if it has none.
    pub description: String,
    // `https://<site>/browse/<KEY>`, if the site could be read from the issue.
    pub url: Option<String>,
}

/// acli on the PATH or in Homebrew's folders; looked up again each time, so installing it
/// while Plex runs is noticed.
pub fn find_acli() -> Option<PathBuf> {
    if crate::IN_TESTS {
        return None;
    }
    let fallbacks: Vec<PathBuf> = FALLBACKS.iter().map(PathBuf::from).collect();
    find_in(std::env::var_os("PATH").as_deref(), &fallbacks)
}

/// The first executable `acli` in `path`'s folders, else the first executable of `fallbacks`.
pub fn find_in(path: Option<&OsStr>, fallbacks: &[PathBuf]) -> Option<PathBuf> {
    let on_path = path
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("acli"));
    on_path
        .chain(fallbacks.iter().cloned())
        .find(|file| is_executable(file))
}

fn is_executable(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(file)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// Checks acli is there and signed in to Jira; its path if so. Blocks: run it in the background.
pub fn check(acli: Option<PathBuf>) -> Result<PathBuf, Problem> {
    let acli = acli.ok_or(Problem::NotInstalled)?;
    let args = ["jira", "auth", "status"].map(String::from);
    let output = run(&acli, &args, TIMEOUT)?;
    status_result(&output)?;
    Ok(acli)
}

/// What a finished acli call printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `acli` with `args` (no shell), giving up after `timeout`. Blocks.
pub fn run(acli: &Path, args: &[String], timeout: Duration) -> Result<Output, Problem> {
    let mut child = Command::new(acli)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => Problem::NotInstalled,
            _ => Problem::Failed(format!("Couldn't run acli: {err}")),
        })?;
    // Read on threads so a chatty acli can't fill a pipe and stall while we wait for it.
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            String::from_utf8_lossy(&bytes).into_owned()
        })
    };
    let stdout = read(child.stdout.take().map(|pipe| Box::new(pipe) as _));
    let stderr = read(child.stderr.take().map(|pipe| Box::new(pipe) as _));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                // The readers are left to finish on their own: something acli started may
                // still hold its pipes.
                return Err(Problem::Failed(format!(
                    "acli didn't answer within {}s",
                    timeout.as_secs()
                )));
            }
            Err(err) => return Err(Problem::Failed(format!("Couldn't wait for acli: {err}"))),
        }
    };
    Ok(Output {
        success: status.success(),
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

/// Whether `acli jira auth status` says it's signed in. The docs describe neither its output
/// nor its exit code, so: signed in when it succeeds without saying otherwise; signed out
/// when its output says so; any other failure is shown as is.
pub fn status_result(output: &Output) -> Result<(), Problem> {
    let text = format!("{}\n{}", output.stdout, output.stderr);
    match (output.success, signed_out(&text)) {
        (_, true) => Err(Problem::NotSignedIn),
        (true, false) => Ok(()),
        (false, false) => Err(failure(output)),
    }
}

/// The problem a failed call (other than the status check) reports.
fn problem(output: &Output) -> Problem {
    if signed_out(&format!("{}\n{}", output.stdout, output.stderr)) {
        Problem::NotSignedIn
    } else {
        failure(output)
    }
}

fn failure(output: &Output) -> Problem {
    let text = match output.stderr.trim() {
        "" => output.stdout.trim(),
        stderr => stderr,
    };
    match text {
        "" => Problem::Failed("acli failed without saying why".into()),
        text => {
            let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
            Problem::Failed(lines.take(3).collect::<Vec<_>>().join(" "))
        }
    }
}

/// Whether acli's output says it isn't signed in (or its sign-in no longer works).
pub fn signed_out(text: &str) -> bool {
    // No bare "401": it's also in ticket keys.
    const SIGNS: [&str; 11] = [
        "not logged in",
        "not authenticated",
        "unauthenticated",
        "unauthorized",
        "not signed in",
        "no account",
        "auth login",
        "login required",
        "please log in",
        "authentication failed",
        "authentication required",
    ];
    let text = text.to_lowercase();
    SIGNS.iter().any(|sign| text.contains(sign))
}

/// Whether `text` looks like a Jira key, e.g. `PROJ-123`.
pub fn is_key(text: &str) -> bool {
    let Some((project, number)) = text.split_once('-') else {
        return false;
    };
    let mut chars = project.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !number.is_empty()
        && number.chars().all(|c| c.is_ascii_digit())
}

/// `text` as a JQL string literal.
fn jql_string(text: &str) -> String {
    let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// JQL finding `query`: by key too when it looks like one (`by_key`), newest first.
pub fn jql(query: &str, by_key: bool) -> String {
    let query = query.trim();
    let text = format!("text ~ {}", jql_string(query));
    let filter = if by_key && is_key(query) {
        format!("key = {} OR {text}", query.to_uppercase())
    } else {
        text
    };
    format!("{filter} ORDER BY updated DESC")
}

/// acli's args to search for `query`.
pub fn search_args(query: &str, by_key: bool) -> Vec<String> {
    let jql = jql(query, by_key);
    let limit = SEARCH_LIMIT.to_string();
    [
        "jira",
        "workitem",
        "search",
        "--jql",
        &jql,
        "--fields",
        "key,summary,status",
    ]
    .into_iter()
    .chain(["--limit", &limit, "--json"])
    .map(String::from)
    .collect()
}

/// acli's args to read ticket `key` (checked with `is_key`).
pub fn view_args(key: &str) -> Vec<String> {
    ["jira", "workitem", "view", key, "--json"]
        .map(String::from)
        .to_vec()
}

/// Tickets matching `query`. Blocks.
pub fn search(acli: &Path, query: &str) -> Result<Vec<Hit>, Problem> {
    let output = run(acli, &search_args(query, true), TIMEOUT)?;
    // Jira rejects the whole JQL when the key doesn't exist: search the text alone then.
    let output = if !output.success
        && is_key(query.trim())
        && !matches!(problem(&output), Problem::NotSignedIn)
    {
        run(acli, &search_args(query, false), TIMEOUT)?
    } else {
        output
    };
    if !output.success {
        return Err(problem(&output));
    }
    parse_search(&output.stdout).map_err(Problem::Failed)
}

/// Ticket `key`. Blocks.
pub fn view(acli: &Path, key: &str) -> Result<Issue, Problem> {
    if !is_key(key) {
        return Err(Problem::Failed(format!("\"{key}\" isn't a Jira key")));
    }
    let output = run(acli, &view_args(key), TIMEOUT)?;
    if !output.success {
        return Err(problem(&output));
    }
    parse_issue(&output.stdout).map_err(Problem::Failed)
}

/// Search results from acli's JSON: a list of issues, or an object with an `issues` list (as
/// Jira's REST API returns them). Issues without a key are left out.
pub fn parse_search(json: &str) -> Result<Vec<Hit>, String> {
    let value: Value = serde_json::from_str(json.trim())
        .map_err(|err| format!("Couldn't read acli's search results: {err}"))?;
    let issues = match &value {
        Value::Array(issues) => issues,
        Value::Object(object) => match object.get("issues") {
            Some(Value::Array(issues)) => issues,
            _ => return Err("acli's search results have no issues list".into()),
        },
        _ => return Err("acli's search results aren't a list".into()),
    };
    let hits = issues.iter().filter_map(|issue| {
        Some(Hit {
            key: issue.get("key")?.as_str()?.to_string(),
            summary: field(issue, "summary")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            status: status_name(field(issue, "status")),
        })
    });
    Ok(hits.collect())
}

/// A ticket from `acli jira workitem view --json`, shaped as Jira's REST issue.
pub fn parse_issue(json: &str) -> Result<Issue, String> {
    let issue: Value = serde_json::from_str(json.trim())
        .map_err(|err| format!("Couldn't read acli's ticket: {err}"))?;
    let key = issue
        .get("key")
        .and_then(Value::as_str)
        .filter(|key| is_key(key));
    let key = key.ok_or("acli's ticket has no key")?.to_string();
    let summary = field(&issue, "summary")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let description = match field(&issue, "description") {
        Some(Value::String(text)) => text.trim().to_string(),
        Some(doc @ Value::Object(_)) => adf_to_markdown(doc),
        _ => String::new(),
    };
    let site = issue.get("self").and_then(Value::as_str).and_then(site_of);
    Ok(Issue {
        url: site.map(|site| format!("https://{site}/browse/{key}")),
        key,
        summary: summary.trim().to_string(),
        description,
    })
}

// An issue's field: under `fields` as Jira returns it, or at the top.
fn field<'a>(issue: &'a Value, name: &str) -> Option<&'a Value> {
    issue
        .get("fields")
        .and_then(|fields| fields.get(name))
        .or_else(|| issue.get(name))
}

fn status_name(status: Option<&Value>) -> String {
    let name = match status {
        Some(Value::String(name)) => Some(name.as_str()),
        Some(status) => status.get("name").and_then(Value::as_str),
        None => None,
    };
    name.unwrap_or_default().to_string()
}

/// The host of an issue's `self` API URL (`https://<site>/rest/...`), if it's a plain host
/// name: the URL comes from acli's output and ends up as a link.
fn site_of(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split('/').next()?;
    let plain = host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'));
    (plain && host.contains('.') && !host.starts_with(['.', '-'])).then_some(host)
}

/// An Atlassian Document Format document (a ticket's description) as Markdown.
pub fn adf_to_markdown(doc: &Value) -> String {
    blocks(children(doc), "\n\n").trim().to_string()
}

fn children(node: &Value) -> &[Value] {
    node.get("content")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn attr<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
    node.get("attrs")?.get(name)
}

fn attr_str<'a>(node: &'a Value, name: &str) -> Option<&'a str> {
    attr(node, name)?.as_str()
}

// Block nodes, each as Markdown, joined by `gap` (a blank line, or a line break in a list item).
fn blocks(nodes: &[Value], gap: &str) -> String {
    let blocks: Vec<String> = nodes
        .iter()
        .map(block)
        .filter(|block| !block.is_empty())
        .collect();
    blocks.join(gap)
}

fn block(node: &Value) -> String {
    let kind = node.get("type").and_then(Value::as_str).unwrap_or_default();
    match kind {
        "paragraph" => inline(children(node)),
        "heading" => {
            let level = attr(node, "level")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .clamp(1, 6);
            format!("{} {}", "#".repeat(level as usize), inline(children(node)))
        }
        "bulletList" => list(node, |_| "- ".to_string()),
        "orderedList" => {
            let start = attr(node, "order").and_then(Value::as_u64).unwrap_or(1);
            list(node, |ix| format!("{}. ", start + ix as u64))
        }
        "codeBlock" => {
            let language = attr_str(node, "language").unwrap_or_default();
            format!("```{language}\n{}\n```", plain(children(node)))
        }
        "blockquote" => prefix_lines(&blocks(children(node), "\n\n"), "> ", "> "),
        "rule" => "---".to_string(),
        "table" => table(node),
        // Text-like nodes standing as blocks.
        "text" | "mention" | "emoji" | "inlineCard" | "hardBreak" | "status" => {
            inline(std::slice::from_ref(node))
        }
        // Panels, expands, layouts …: their content; media and the like: nothing.
        _ => blocks(children(node), "\n\n"),
    }
}

// A list's items, each led by `marker(index)`, their following lines indented under it.
fn list(node: &Value, marker: impl Fn(usize) -> String) -> String {
    let items = children(node).iter().enumerate().map(|(ix, item)| {
        let marker = marker(ix);
        let indent = " ".repeat(marker.len());
        prefix_lines(&blocks(children(item), "\n"), &marker, &indent)
    });
    items.collect::<Vec<_>>().join("\n")
}

// `text` with `first` before its first line and `rest` before the others (blank ones too, for
// quotes; trailing spaces trimmed).
fn prefix_lines(text: &str, first: &str, rest: &str) -> String {
    let lines = text.lines().enumerate().map(|(ix, line)| {
        let prefix = if ix == 0 { first } else { rest };
        format!("{prefix}{line}").trim_end().to_string()
    });
    lines.collect::<Vec<_>>().join("\n")
}

// A Markdown table; the first row is the header (Markdown needs one).
fn table(node: &Value) -> String {
    let rows: Vec<Vec<String>> = children(node)
        .iter()
        .map(|row| {
            let cells = children(row).iter().map(|cell| {
                let text = blocks(children(cell), " ");
                text.replace('\n', " ").replace('|', "\\|")
            });
            cells.collect()
        })
        .filter(|cells: &Vec<String>| !cells.is_empty())
        .collect();
    let Some(width) = rows.iter().map(Vec::len).max() else {
        return String::new();
    };
    let line = |cells: &[String]| {
        let cells = (0..width).map(|ix| cells.get(ix).map_or("", String::as_str));
        format!("| {} |", cells.collect::<Vec<_>>().join(" | "))
    };
    let mut lines = vec![line(&rows[0]), line(&vec!["---".to_string(); width])];
    lines.extend(rows[1..].iter().map(|row| line(row)));
    lines.join("\n")
}

// Inline nodes as Markdown text.
fn inline(nodes: &[Value]) -> String {
    nodes.iter().map(inline_node).collect()
}

fn inline_node(node: &Value) -> String {
    let kind = node.get("type").and_then(Value::as_str).unwrap_or_default();
    match kind {
        "text" => marked(node),
        "hardBreak" => "\n".to_string(),
        "mention" => attr_str(node, "text").map_or_else(
            || format!("@{}", attr_str(node, "id").unwrap_or("someone")),
            String::from,
        ),
        "emoji" => attr_str(node, "text")
            .or_else(|| attr_str(node, "shortName"))
            .unwrap_or_default()
            .to_string(),
        "inlineCard" => attr_str(node, "url").map_or_else(String::new, |url| format!("<{url}>")),
        "status" => attr_str(node, "text").unwrap_or_default().to_string(),
        _ => inline(children(node)),
    }
}

// A text node with its marks: code, emphasis, strike, then the link around it all.
fn marked(node: &Value) -> String {
    let mut text = node
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let marks = node
        .get("marks")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let has = |name: &str| {
        marks
            .iter()
            .any(|mark| mark.get("type").and_then(Value::as_str) == Some(name))
    };
    if text.trim().is_empty() {
        return text;
    }
    if has("code") {
        text = format!("`{text}`");
    }
    if has("em") {
        text = format!("*{text}*");
    }
    if has("strong") {
        text = format!("**{text}**");
    }
    if has("strike") {
        text = format!("~~{text}~~");
    }
    let link = marks
        .iter()
        .find(|mark| mark.get("type").and_then(Value::as_str) == Some("link"))
        .and_then(|mark| attr_str(mark, "href"));
    if let Some(href) = link {
        text = format!("[{text}]({href})");
    }
    text
}

// The text of a code block's nodes, without marks.
fn plain(nodes: &[Value]) -> String {
    let text = nodes
        .iter()
        .map(|node| match node.get("type").and_then(Value::as_str) {
            Some("hardBreak") => "\n",
            _ => node.get("text").and_then(Value::as_str).unwrap_or_default(),
        });
    text.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Fresh empty dir per test; removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("plex-jira-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn script(&self, name: &str, body: &str) -> PathBuf {
            let file = self.0.join(name);
            std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            file
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn output(success: bool, stdout: &str, stderr: &str) -> Output {
        Output {
            success,
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    #[test]
    fn finds_an_executable_acli_on_the_path_then_in_fallbacks() {
        let tmp = TempDir::new("find");
        let (empty, bin, brew) = (tmp.0.join("empty"), tmp.0.join("bin"), tmp.0.join("brew"));
        for dir in [&empty, &bin, &brew] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let fallback = brew.join("acli");
        let path = std::env::join_paths([&empty, &bin]).unwrap();
        assert_eq!(find_in(Some(&path), std::slice::from_ref(&fallback)), None);

        // Not executable, or a folder: not it.
        std::fs::write(bin.join("acli"), "").unwrap();
        std::fs::create_dir_all(empty.join("acli")).unwrap();
        assert_eq!(find_in(Some(&path), std::slice::from_ref(&fallback)), None);

        let brewed = TempDir::script(&tmp, "brew/acli", "");
        assert_eq!(
            find_in(Some(&path), std::slice::from_ref(&fallback)),
            Some(brewed.clone())
        );
        assert_eq!(find_in(None, std::slice::from_ref(&fallback)), Some(brewed));

        let on_path = TempDir::script(&tmp, "bin/acli", "");
        assert_eq!(
            find_in(Some(&path), std::slice::from_ref(&fallback)),
            Some(on_path)
        );
    }

    #[test]
    fn check_without_acli_is_not_installed() {
        assert_eq!(check(None), Err(Problem::NotInstalled));
        let missing = PathBuf::from("/nonexistent/plex/acli");
        assert_eq!(check(Some(missing)), Err(Problem::NotInstalled));
    }

    #[test]
    fn check_runs_auth_status() {
        let tmp = TempDir::new("check");
        let signed_in = tmp.script(
            "in",
            "[ \"$*\" = 'jira auth status' ] || exit 3\necho '✓ Authenticated as me@example.com'",
        );
        assert_eq!(check(Some(signed_in.clone())), Ok(signed_in));
        let signed_out = tmp.script("out", "echo 'Error: not logged in' >&2\nexit 1");
        assert_eq!(check(Some(signed_out)), Err(Problem::NotSignedIn));
        let broken = tmp.script("broken", "printf 'panic: boom\\n  at main\\n' >&2\nexit 2");
        assert_eq!(
            check(Some(broken)),
            Err(Problem::Failed("panic: boom at main".into()))
        );
    }

    #[test]
    fn run_gives_up_on_a_hung_acli() {
        let tmp = TempDir::new("hung");
        let hung = tmp.script("acli", "exec sleep 10");
        let started = Instant::now();
        let result = run(&hung, &[], Duration::from_millis(200));
        assert!(matches!(result, Err(Problem::Failed(text)) if text.contains("didn't answer")));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn status_output_tells_signed_in_from_signed_out() {
        assert_eq!(status_result(&output(true, "✓ Authenticated", "")), Ok(()));
        assert_eq!(
            status_result(&output(true, "Not logged in. Run acli jira auth login", "")),
            Err(Problem::NotSignedIn)
        );
        assert_eq!(
            status_result(&output(false, "", "unauthorized (401)")),
            Err(Problem::NotSignedIn)
        );
        assert_eq!(
            status_result(&output(false, "", "\n  unexpected error\n")),
            Err(Problem::Failed("unexpected error".into()))
        );
        assert_eq!(
            status_result(&output(false, "", "")),
            Err(Problem::Failed("acli failed without saying why".into()))
        );
    }

    #[test]
    fn keys_are_letters_then_a_dash_and_digits() {
        assert!(is_key("PROJ-123"));
        assert!(is_key("ab_2-7"));
        for text in [
            "PROJ",
            "PROJ-",
            "-1",
            "1A-2",
            "PROJ-12a",
            "PR J-1",
            "--jql=x-1",
            "A-1-2",
        ] {
            assert!(!is_key(text), "{text}");
        }
    }

    #[test]
    fn jql_escapes_the_query_and_searches_keys_too() {
        assert_eq!(
            jql(" login bug ", true),
            "text ~ \"login bug\" ORDER BY updated DESC"
        );
        assert_eq!(
            jql("say \"hi\" \\o/", true),
            "text ~ \"say \\\"hi\\\" \\\\o/\" ORDER BY updated DESC"
        );
        assert_eq!(
            jql("proj-12", true),
            "key = PROJ-12 OR text ~ \"proj-12\" ORDER BY updated DESC"
        );
        assert_eq!(
            jql("proj-12", false),
            "text ~ \"proj-12\" ORDER BY updated DESC"
        );
    }

    #[test]
    fn args_are_separate() {
        assert_eq!(
            search_args("x", true),
            [
                "jira",
                "workitem",
                "search",
                "--jql",
                "text ~ \"x\" ORDER BY updated DESC",
                "--fields",
                "key,summary,status",
                "--limit",
                "20",
                "--json"
            ]
        );
        assert_eq!(
            view_args("A-1"),
            ["jira", "workitem", "view", "A-1", "--json"]
        );
    }

    // A fake acli printing `SEARCH` for any search, or failing on a key JQL.
    const SEARCH: &str =
        r#"[{"key":"PROJ-7","fields":{"summary":"Fix login","status":{"name":"To Do"}}}]"#;

    #[test]
    fn search_falls_back_to_text_when_the_key_is_unknown() {
        let tmp = TempDir::new("search");
        let acli = tmp.script(
            "acli",
            &format!(
                "case \"$5\" in key*) echo \"The value 'PROJ-99' does not exist for the field 'key'.\" >&2; exit 1;; esac\necho '{SEARCH}'"
            ),
        );
        let hit = Hit {
            key: "PROJ-7".into(),
            summary: "Fix login".into(),
            status: "To Do".into(),
        };
        assert_eq!(search(&acli, "proj-99"), Ok(vec![hit.clone()]));
        assert_eq!(search(&acli, "login"), Ok(vec![hit]));

        let signed_out = tmp.script("out", "echo 'unauthorized' >&2\nexit 1");
        assert_eq!(search(&signed_out, "proj-99"), Err(Problem::NotSignedIn));
        let failing = tmp.script("fail", "echo 'bad JQL' >&2\nexit 1");
        assert_eq!(
            search(&failing, "x"),
            Err(Problem::Failed("bad JQL".into()))
        );
    }

    #[test]
    fn view_checks_the_key_and_reads_the_ticket() {
        let tmp = TempDir::new("view");
        let acli = tmp.script(
            "acli",
            r#"[ "$4" = PROJ-7 ] || exit 1
echo '{"key":"PROJ-7","self":"https://acme.atlassian.net/rest/api/3/issue/10001","fields":{"summary":"Fix login","description":"Steps"}}'"#,
        );
        let issue = view(&acli, "PROJ-7").unwrap();
        assert_eq!(issue.description, "Steps");
        assert!(matches!(view(&acli, "--web"), Err(Problem::Failed(_))));
        let buggy = tmp.script("buggy", "echo 'unexpected error' >&2\nexit 1");
        assert_eq!(
            view(&buggy, "PROJ-7"),
            Err(Problem::Failed("unexpected error".into()))
        );
    }

    #[test]
    fn parses_search_results_as_a_list_or_under_issues() {
        let hits = parse_search(SEARCH).unwrap();
        assert_eq!(hits[0].key, "PROJ-7");
        let wrapped = json!({"issues": [
            {"key": "A-1", "fields": {"summary": "One", "status": {"name": "Done"}}},
            {"key": "A-2", "summary": "Two", "status": "In Progress"},
            {"fields": {"summary": "no key"}},
        ]});
        let hits = parse_search(&wrapped.to_string()).unwrap();
        let hits: Vec<_> = hits
            .iter()
            .map(|hit| (hit.key.as_str(), hit.summary.as_str(), hit.status.as_str()))
            .collect();
        assert_eq!(
            hits,
            [("A-1", "One", "Done"), ("A-2", "Two", "In Progress")]
        );
        assert!(parse_search("[]").unwrap().is_empty());
        assert!(parse_search("Error").is_err());
        assert!(parse_search("{}").is_err());
    }

    #[test]
    fn parses_a_ticket_with_its_site_link() {
        let issue = json!({
            "key": "PROJ-7",
            "self": "https://acme.atlassian.net/rest/api/3/issue/10001",
            "fields": {
                "summary": " Fix login ",
                "status": {"name": "To Do"},
                "description": {"type": "doc", "version": 1, "content": [
                    {"type": "paragraph", "content": [{"type": "text", "text": "It breaks."}]}
                ]}
            }
        });
        assert_eq!(
            parse_issue(&issue.to_string()).unwrap(),
            Issue {
                key: "PROJ-7".into(),
                summary: "Fix login".into(),
                description: "It breaks.".into(),
                url: Some("https://acme.atlassian.net/browse/PROJ-7".into()),
            }
        );
        let bare = json!({"key": "PROJ-7", "fields": {"summary": "x", "description": null}});
        let bare = parse_issue(&bare.to_string()).unwrap();
        assert_eq!((bare.description.as_str(), bare.url), ("", None));
        assert!(parse_issue(r#"{"key": "--web"}"#).is_err());
        assert!(parse_issue("not json").is_err());
    }

    #[test]
    fn only_plain_https_hosts_make_links() {
        assert_eq!(
            site_of("https://acme.atlassian.net/rest/api/3/issue/1"),
            Some("acme.atlassian.net")
        );
        assert_eq!(site_of("http://acme.atlassian.net/rest"), None);
        assert_eq!(site_of("https://evil.com@x/rest"), None);
        assert_eq!(site_of("https://localhost/rest"), None);
        assert_eq!(site_of("https://a.b\"onclick/rest"), None);
    }

    fn text(text: &str) -> Value {
        json!({"type": "text", "text": text})
    }

    fn para(content: Vec<Value>) -> Value {
        json!({"type": "paragraph", "content": content})
    }

    fn doc(content: Vec<Value>) -> Value {
        json!({"type": "doc", "version": 1, "content": content})
    }

    #[test]
    fn adf_headings_paragraphs_and_marks() {
        let marked =
            |text: &str, marks: Value| json!({"type": "text", "text": text, "marks": marks});
        let doc = doc(vec![
            json!({"type": "heading", "attrs": {"level": 2}, "content": [text("Steps")]}),
            para(vec![
                text("Run "),
                marked("make", json!([{"type": "code"}])),
                text(", "),
                marked("bold", json!([{"type": "strong"}])),
                text(" "),
                marked("both", json!([{"type": "strong"}, {"type": "em"}])),
                text(" "),
                marked("gone", json!([{"type": "strike"}])),
                text(" "),
                marked(
                    "docs",
                    json!([{"type": "link", "attrs": {"href": "https://x.dev"}}]),
                ),
                json!({"type": "hardBreak"}),
                text("next line"),
            ]),
            json!({"type": "rule"}),
            para(vec![
                json!({"type": "mention", "attrs": {"id": "1", "text": "@Ana"}}),
                text(" "),
                json!({"type": "emoji", "attrs": {"shortName": ":smile:", "text": "😄"}}),
                text(" "),
                json!({"type": "inlineCard", "attrs": {"url": "https://x.dev/a"}}),
            ]),
        ]);
        assert_eq!(
            adf_to_markdown(&doc),
            "## Steps\n\nRun `make`, **bold** ***both*** ~~gone~~ [docs](https://x.dev)\nnext line\n\n---\n\n@Ana 😄 <https://x.dev/a>"
        );
    }

    #[test]
    fn adf_lists_nest() {
        let item = |content: Vec<Value>| json!({"type": "listItem", "content": content});
        let doc = doc(vec![
            json!({"type": "bulletList", "content": [
                item(vec![
                    para(vec![text("one")]),
                    json!({"type": "orderedList", "attrs": {"order": 3}, "content": [
                        item(vec![para(vec![text("three")])]),
                        item(vec![para(vec![text("four")])]),
                    ]}),
                ]),
                item(vec![para(vec![text("two")])]),
            ]}),
            para(vec![text("after")]),
        ]);
        assert_eq!(
            adf_to_markdown(&doc),
            "- one\n  3. three\n  4. four\n- two\n\nafter"
        );
    }

    #[test]
    fn adf_code_quotes_and_tables() {
        let cell =
            |kind: &str, text_: &str| json!({"type": kind, "content": [para(vec![text(text_)])]});
        let doc = doc(vec![
            json!({"type": "codeBlock", "attrs": {"language": "rust"}, "content": [text("fn main() {}\n// done")]}),
            json!({"type": "blockquote", "content": [para(vec![text("quoted")]), para(vec![text("more")])]}),
            json!({"type": "table", "content": [
                {"type": "tableRow", "content": [cell("tableHeader", "Name"), cell("tableHeader", "Value")]},
                {"type": "tableRow", "content": [cell("tableCell", "a|b"), cell("tableCell", "1")]},
            ]}),
        ]);
        assert_eq!(
            adf_to_markdown(&doc),
            "```rust\nfn main() {}\n// done\n```\n\n> quoted\n>\n> more\n\n| Name | Value |\n| --- | --- |\n| a\\|b | 1 |"
        );
    }

    #[test]
    fn adf_unknown_nodes_show_their_content_or_nothing() {
        let doc = doc(vec![
            json!({"type": "panel", "attrs": {"panelType": "info"}, "content": [para(vec![text("note")])]}),
            json!({"type": "mediaSingle", "content": [{"type": "media", "attrs": {"id": "x"}}]}),
            para(vec![
                json!({"type": "date", "attrs": {"timestamp": "1"}}),
                text("end"),
            ]),
        ]);
        assert_eq!(adf_to_markdown(&doc), "note\n\nend");
        assert_eq!(adf_to_markdown(&json!({})), "");
    }
}
