//! Pull requests on GitHub, through its `gh` command.

use super::*;
use serde_json::{Value, json};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

const FIELDS: &str = "number,title,body,url,state,isDraft,reviewDecision,mergeable,statusCheckRollup,\
                      headRefName,headRefOid,baseRefName,comments,reviews";
const THREADS: &str = "query($owner:String!,$name:String!,$number:Int!){\
    repository(owner:$owner,name:$name){pullRequest(number:$number){reviewThreads(first:100){\
    pageInfo{hasNextPage} nodes{id isResolved path line originalLine diffSide comments(first:100){pageInfo{hasNextPage} nodes{id author{login} viewerDidAuthor body url}}}}}}}";

fn gh(dir: &Path, args: &[&str]) -> Result<String> {
    gh_with(dir, args, None)
}

fn is_missing(error: &anyhow::Error) -> bool {
    let error = error.downcast_ref::<std::io::Error>();
    error.is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

const LONGEST: Duration = Duration::from_secs(3 * 60);

/// Without this `gh` waits for ever on a network that does not answer.
pub fn finish(command: &mut Command) -> Result<Output> {
    let child = command.stdout(Stdio::piped()).stderr(Stdio::piped());
    // Together with the git and ssh it starts, which would hold the output open.
    let child = child.process_group(0);
    let child = child.spawn()?;
    let group = format!("-{}", child.id());
    let (running, ended) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if ended.recv_timeout(LONGEST) == Err(RecvTimeoutError::Timeout) {
            let _ = Command::new("kill").args(["-KILL", "--", &group]).status();
        }
    });
    let output = child.wait_with_output()?;
    drop(running);
    if output.status.code().is_none() {
        bail!("GitHub did not answer in time.");
    }
    Ok(output)
}

/// `input` is what the program gets to read.
fn gh_with(dir: &Path, args: &[&str], input: Option<&Value>) -> Result<String> {
    let mut command = Command::new("gh");
    command
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1");
    // It starts git, for example to push.
    let ignored = crate::git::guard(&mut command, dir, true)?;
    if let Some(input) = input {
        use std::io::{Seek as _, Write as _};
        let mut file = tempfile::tempfile()?;
        file.write_all(input.to_string().as_bytes())?;
        file.rewind()?;
        command.stdin(file);
    }
    let output = match finish(&mut command) {
        Err(error) if is_missing(&error) => {
            bail!(
                "Install GitHub's `gh` command and run `gh auth login` to work with pull requests."
            )
        }
        output => output?,
    };
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        bail!("{}{}", error.trim(), crate::git::left_out(&ignored));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn author(value: &Value) -> String {
    let name = value["author"]["login"].as_str();
    name.unwrap_or("someone").to_owned()
}

fn check(value: &Value) -> Option<Check> {
    let text = |key: &str| value[key].as_str().unwrap_or_default();
    // Either a check run or an older commit status.
    let name = value["name"].as_str().or(value["context"].as_str())?;
    let done = text("conclusion").to_owned() + text("state");
    let outcome = match done.as_str() {
        "SUCCESS" => Outcome::Passed,
        "NEUTRAL" | "SKIPPED" => Outcome::Skipped,
        "" | "PENDING" | "EXPECTED" => Outcome::Pending,
        _ => Outcome::Failed,
    };
    let workflow = text("workflowName");
    Some(Check {
        name: if workflow.is_empty() {
            name.into()
        } else {
            format!("{workflow} / {name}")
        },
        outcome,
        url: (text("detailsUrl").to_owned() + text("targetUrl")),
    })
}

fn parse(value: &Value, threads: &Value) -> Result<Pull> {
    let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    // A check that ran again is there twice, and only its last run counts.
    let mut runs = list(&value["statusCheckRollup"]);
    runs.sort_by_key(|run| run["startedAt"].as_str().unwrap_or_default().to_owned());
    let mut checks: Vec<Check> = Vec::new();
    for run in runs.iter().filter_map(check) {
        checks.retain(|c| c.name != run.name);
        checks.push(run);
    }
    checks.sort_by(|a, b| (a.outcome, &a.name).cmp(&(b.outcome, &b.name)));
    let mut remarks: Vec<Remark> = Vec::new();
    for thread in list(threads) {
        let comments = list(&thread["comments"]["nodes"]);
        let Some(first) = comments.first() else {
            continue;
        };
        let note = |comment: &Value| Note {
            id: comment["id"].as_str().unwrap_or_default().into(),
            author: author(comment),
            text: readable(comment["body"].as_str().unwrap_or_default()),
            hidden: hidden(comment["body"].as_str().unwrap_or_default()),
            own: comment["viewerDidAuthor"] == true,
        };
        let notes: Vec<Note> = comments.iter().map(note).collect();
        remarks.push(Remark {
            author: author(first),
            text: in_one(&notes),
            notes,
            place: thread["path"]
                .as_str()
                .map(|path| (path.to_owned(), thread["line"].as_u64())),
            old: thread["diffSide"] == "LEFT",
            thread: thread["id"].as_str().map(|id| Thread {
                id: id.into(),
                resolvable: true,
            }),
            url: first["url"].as_str().unwrap_or_default().into(),
            resolved: thread["isResolved"] == true,
        });
    }
    // What was said about all of it comes after the lines, as it is less to act on.
    for remark in list(&value["reviews"])
        .iter()
        .chain(&list(&value["comments"]))
    {
        let said = readable(remark["body"].as_str().unwrap_or_default());
        if said.is_empty() || remark["isMinimized"] == true {
            continue;
        }
        remarks.push(Remark {
            author: author(remark),
            text: said,
            notes: vec![],
            place: None,
            old: false,
            thread: None,
            url: match remark["url"].as_str() {
                Some(url) => url.into(),
                None => text("url"),
            },
            resolved: false,
        });
    }
    Ok(Pull {
        number: value["number"].as_u64().context("no pull request")?,
        title: text("title"),
        body: readable(&text("body")),
        url: text("url"),
        state: match text("state").as_str() {
            "MERGED" => State::Merged,
            "CLOSED" => State::Closed,
            _ if value["isDraft"] == true => State::Draft,
            _ => State::Open,
        },
        base: text("baseRefName"),
        head: text("headRefName"),
        commit: text("headRefOid"),
        unpushed: 0,
        unread: None,
        review: decision(&text("reviewDecision")).into(),
        conflicts: text("mergeable") == "CONFLICTING",
        checks,
        remarks,
        service: Kind::GitHub,
    })
}

fn briefs(answer: &str) -> Result<Vec<Brief>> {
    let all: Vec<Value> = serde_json::from_str(answer).context("the answer of gh could not be read")?;
    let brief = |value: &Value| {
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        Brief {
            number: value["number"].as_u64().unwrap_or_default(),
            title: text("title"),
            author: author(value),
            head: text("headRefName"),
            url: text("url"),
            draft: value["isDraft"] == true,
            review: decision(&text("reviewDecision")).into(),
            day: day(&value["updatedAt"]),
        }
    };
    Ok(all.iter().map(brief).collect())
}

fn decision(word: &str) -> &'static str {
    match word {
        "APPROVED" => "Approved",
        "CHANGES_REQUESTED" => "Changes requested",
        "REVIEW_REQUIRED" => "Review required",
        _ => "",
    }
}

/// Whether `gh` is signed in there, for companies with their own GitHub.
pub fn knows(host: &str) -> bool {
    let args = ["auth", "token", "--hostname", host];
    let output = Command::new("gh").args(args).output();
    output.is_ok_and(|o| o.status.success() && !o.stdout.is_empty())
}

/// GitHub, for one folder.
pub struct GitHub<'a>(pub &'a Path);

impl GitHub<'_> {
    fn view(&self, which: &[&str]) -> Result<Option<Pull>> {
        let args = [&["pr", "view"][..], which, &["--json", FIELDS]].concat();
        let answer = match gh(self.0, &args) {
            Ok(answer) => answer,
            // The words differ by version, and a new branch has no upstream yet.
            Err(error) if error.to_string().contains("no pull requests found") => return Ok(None),
            Err(error) if error.to_string().contains("no open pull requests") => return Ok(None),
            Err(error) => return Err(error),
        };
        let value: Value = serde_json::from_str(&answer)?;
        let (threads, unread) = match threads(self.0, &value) {
            Ok(mut threads) => {
                let more = |list: &Value| list["pageInfo"]["hasNextPage"] == true;
                let inside = threads["nodes"].as_array().into_iter().flatten();
                let cut = more(&threads) || inside.clone().any(|thread| more(&thread["comments"]));
                let text = "there are more than 100, and only the first are shown";
                (threads["nodes"].take(), cut.then(|| text.into()))
            }
            Err(error) => (Value::Null, Some(format!("{error:#}"))),
        };
        let pull = parse(&value, &threads)?;
        Ok(Some(Pull { unread, ..pull }))
    }
}

impl Service for GitHub<'_> {
    fn find(&self, _: &str) -> Result<Option<Pull>> {
        self.view(&[])
    }

    fn numbered(&self, number: u64) -> Result<Option<Pull>> {
        self.view(&[&number.to_string()])
    }

    fn open(&self) -> Result<Vec<Brief>> {
        let fields = "number,title,author,headRefName,url,isDraft,reviewDecision,updatedAt";
        let search = "sort:updated-desc";
        let answer = gh(self.0, &["pr", "list", "--search", search, "--limit", "100", "--json", fields])?;
        briefs(&answer)
    }

    fn log_of(&self, check: &Check) -> Result<String> {
        log_of(self.0, check)
    }

    fn default_branch(&self) -> Option<String> {
        let answer = gh(self.0, &["repo", "view", "--json", "defaultBranchRef"]).ok()?;
        let value: Value = serde_json::from_str(&answer).ok()?;
        let name = value["defaultBranchRef"]["name"].as_str()?;
        Some(name.to_owned())
    }

    fn create(&self, new: &New) -> Result<()> {
        let mut args = vec![
            "pr",
            "create",
            "--title",
            &new.title,
            "--body",
            &new.body,
            "--base",
            &new.base,
            "--head",
            &new.branch,
        ];
        if new.draft {
            args.push("--draft");
        }
        gh(self.0, &args).map(drop)
    }

    fn merge(&self, number: u64, how: &str, commit: &str) -> Result<()> {
        let (number, how) = (number.to_string(), format!("--{how}"));
        let args = ["pr", "merge", &number, &how, "--match-head-commit", commit];
        gh(self.0, &args).map(drop)
    }

    fn change(&self, number: u64, what: &str) -> Result<()> {
        gh(self.0, &["pr", what, &number.to_string()]).map(drop)
    }

    fn check_out(&self, number: u64) -> Result<()> {
        self.change(number, "checkout")
    }

    fn diff(&self, number: u64) -> Result<String> {
        gh(self.0, &["pr", "diff", &number.to_string(), "--color", "never"])
    }

    fn comment(&self, number: u64, commit: &str, at: Option<&Place>, text: &str) -> Result<()> {
        let Some(at) = at else {
            let args = ["pr", "comment", &number.to_string(), "--body", text];
            return gh(self.0, &args).map(drop);
        };
        let mut comment = placed(at, text);
        if at.line.is_none() {
            comment["subject_type"] = "file".into();
        }
        comment["commit_id"] = commit.into();
        let place = format!("repos/{{owner}}/{{repo}}/pulls/{number}/comments");
        gh_with(self.0, &["api", &place, "--input", "-"], Some(&comment)).map(drop)
    }

    fn reply(&self, pull: &Pull, thread: &Thread, text: &str) -> Result<()> {
        let query = "mutation($id:ID!,$body:String!){addPullRequestReviewThreadReply(\
                     input:{pullRequestReviewThreadId:$id,body:$body}){comment{id}}}";
        self.change_thread(pull, query, thread, &[&format!("body={text}")])
    }

    fn resolve(&self, pull: &Pull, thread: &Thread, on: bool) -> Result<()> {
        let query = match on {
            true => "mutation($id:ID!){resolveReviewThread(input:{threadId:$id}){thread{id}}}",
            false => "mutation($id:ID!){unresolveReviewThread(input:{threadId:$id}){thread{id}}}",
        };
        self.change_thread(pull, query, thread, &[])
    }

    fn rewrite(&self, pull: &Pull, _: &Thread, note: &str, text: Option<&str>) -> Result<()> {
        let note = Thread {
            id: note.into(),
            resolvable: false,
        };
        match text {
            Some(text) => {
                let query = "mutation($id:ID!,$body:String!){updatePullRequestReviewComment(\
                             input:{pullRequestReviewCommentId:$id,body:$body}){clientMutationId}}";
                self.change_thread(pull, query, &note, &[&format!("body={text}")])
            }
            None => {
                let query = "mutation($id:ID!){deletePullRequestReviewComment(input:{id:$id})\
                             {clientMutationId}}";
                self.change_thread(pull, query, &note, &[])
            }
        }
    }

    fn submit(&self, pull: &Pull, review: &Review) -> Result<()> {
        let number = pull.number.to_string();
        let now = gh(self.0, &["pr", "view", &number, "--json", "headRefOid"])?;
        let now: Value = serde_json::from_str(&now)?;
        ensure!(now["headRefOid"] == pull.commit, "{MOVED}");
        let lines = &review.comments;
        ensure!(
            lines.iter().all(|(at, _)| at.line.is_some()),
            "a review on GitHub cannot hold comments on whole files"
        );
        let body = json!({
            "commit_id": pull.commit,
            "event": match review.verdict {
                Verdict::Comment => "COMMENT",
                Verdict::Approve => "APPROVE",
                Verdict::RequestChanges => "REQUEST_CHANGES",
            },
            "body": review.text,
            "comments": lines.iter().map(|(at, text)| placed(at, text)).collect::<Vec<_>>(),
        });
        let place = format!("repos/{{owner}}/{{repo}}/pulls/{}/reviews", pull.number);
        if !lines.is_empty() || !review.text.is_empty() || review.verdict != Verdict::Comment {
            gh_with(self.0, &["api", &place, "--input", "-"], Some(&body))?;
        }
        Ok(())
    }
}

/// A comment the way GitHub wants its place.
fn placed(at: &Place, text: &str) -> Value {
    let side = |old: bool| if old { "LEFT" } else { "RIGHT" };
    let mut comment = json!({ "path": at.path, "body": text });
    if let Some(line) = at.line {
        comment["line"] = line.into();
        comment["side"] = side(at.old).into();
    }
    if let Some((old, line)) = at.start {
        comment["start_line"] = line.into();
        comment["start_side"] = side(old).into();
    }
    comment
}

impl GitHub<'_> {
    fn change_thread(&self, pull: &Pull, query: &str, thread: &Thread, more: &[&str]) -> Result<()> {
        let host = super::host_of(&pull.url).unwrap_or("github.com".into());
        let (query, id) = (format!("query={query}"), format!("id={}", thread.id));
        let mut args = vec!["api", "graphql", "--hostname", &host, "-f", &query, "-f", &id];
        for field in more {
            args.extend(["-f", field]);
        }
        gh(self.0, &args).map(drop)
    }
}

fn threads(dir: &Path, pull: &Value) -> Result<Value> {
    let url = pull["url"].as_str().unwrap_or_default();
    let mut parts = url.split_once("://").map_or(url, |(_, rest)| rest).split('/');
    let (Some(host), Some(owner), Some(name)) = (parts.next(), parts.next(), parts.next()) else {
        bail!("unknown address {url}");
    };
    let answer = gh(
        dir,
        &[
            "api",
            "graphql",
            "--hostname",
            host,
            "-f",
            &format!("query={THREADS}"),
            "-f",
            &format!("owner={owner}"),
            "-f",
            &format!("name={name}"),
            "-F",
            &format!("number={}", pull["number"]),
        ],
    )?;
    let mut answer: Value = serde_json::from_str(&answer)?;
    let threads = &mut answer["data"]["repository"]["pullRequest"]["reviewThreads"];
    Ok(threads.take())
}

/// The part of the address after a name, such as the 5 in `…/job/5`.
pub(super) fn number_after<'a>(url: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = url.split_once(&format!("/{name}/"))?;
    let end = rest.find(|c: char| !c.is_ascii_digit());
    let number = &rest[..end.unwrap_or(rest.len())];
    (!number.is_empty()).then_some(number)
}

/// The end of what a failed check wrote. Only GitHub Actions keeps logs where `gh` finds them.
fn log_of(dir: &Path, check: &Check) -> Result<String> {
    let job = number_after(&check.url, "job").context("this check keeps its log elsewhere")?;
    let log = gh(dir, &["run", "view", "--job", job, "--log-failed"])?;
    let mut text = String::new();
    for line in log.lines() {
        // Job, step, then the time and the text.
        let line = line.splitn(3, '\t').last().unwrap_or_default();
        let line = match line.split_once(' ') {
            Some((time, rest)) if time.ends_with('Z') && time.contains('T') => rest,
            _ => line,
        };
        text.push_str(line);
        text.push('\n');
    }
    Ok(end_of(&text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_list_of_gh_is_read() {
        let one = r#"[{"number":7,"title":"Add x","author":{"login":"ann"},"headRefName":"x","url":"https://h/7",
            "isDraft":true,"reviewDecision":"REVIEW_REQUIRED","updatedAt":"2026-05-04T10:00:00Z"}]"#;
        let found = briefs(one).unwrap().remove(0);
        assert_eq!((found.number, &*found.author, &*found.day), (7, "ann", "2026-05-04"));
        assert!(found.draft && found.review == "Review required");
    }

    #[test]
    fn reads_what_gh_says() {
        // Shaped like the answer for a pull request of cli/cli in December 2026.
        let value = json!({
            "number": 7, "title": "Fix it", "url": "https://github.com/a/b/pull/7", "state": "OPEN",
            "isDraft": false, "reviewDecision": "REVIEW_REQUIRED", "mergeable": "CONFLICTING",
            "baseRefName": "main", "headRefName": "fix",
            "statusCheckRollup": [
                { "__typename": "CheckRun", "name": "lint", "workflowName": "CI", "status": "COMPLETED",
                  "startedAt": "2026-12-02T10:00:00Z",
                  "conclusion": "SUCCESS", "detailsUrl": "https://github.com/a/b/actions/runs/1/job/2" },
                { "__typename": "CheckRun", "name": "test", "workflowName": "CI", "status": "IN_PROGRESS",
                  "conclusion": "", "detailsUrl": "" },
                { "__typename": "CheckRun", "name": "lint", "workflowName": "CI", "status": "COMPLETED",
                  "startedAt": "2026-12-01T10:00:00Z", "conclusion": "FAILURE", "detailsUrl": "" },
                { "__typename": "StatusContext", "context": "deploy", "state": "FAILURE", "targetUrl": "https://x.example" }
            ],
            "comments": [
                { "author": { "login": "bot" }, "body": "<!-- hidden -->\nHello", "url": "u1", "isMinimized": false },
                { "author": { "login": "bot" }, "body": "<!-- only this -->", "url": "u2" }
            ],
            "reviews": [{ "author": { "login": "ann" }, "body": "" }]
        });
        let threads = json!([{ "id": "T1", "isResolved": true, "path": "src/a.rs", "line": 3, "comments": { "nodes": [
            { "author": { "login": "ann" }, "body": "Why?", "url": "u3" },
            { "author": null, "body": "Because.", "url": "u4" } ] } }]);
        let pull = parse(&value, &threads).unwrap();
        let outcomes: Vec<_> = (pull.checks.iter())
            .map(|c| (c.name.as_str(), c.outcome))
            .collect();
        assert_eq!(
            outcomes,
            [
                ("deploy", Outcome::Failed),
                ("CI / test", Outcome::Pending),
                ("CI / lint", Outcome::Passed)
            ]
        );
        assert!(pull.conflicts && pull.badge().failing && pull.open());
        assert_eq!(pull.review, "Review required");
        assert_eq!(pull.remarks.len(), 2);
        assert_eq!(pull.remarks[0].text, "Why?\n\n**someone:** Because.");
        assert_eq!(pull.remarks[0].place, Some(("src/a.rs".into(), Some(3))));
        assert!(pull.remarks[0].resolved);
        assert_eq!(pull.remarks[1].text, "Hello");
        assert_eq!(number_after(&pull.checks[2].url, "job"), Some("2"));
    }
}
