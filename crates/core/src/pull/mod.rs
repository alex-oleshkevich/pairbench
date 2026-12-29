//! Pull requests of a branch, on GitHub, GitLab, Gitea or Forgejo. All blocking.

mod gitea;
mod github;
mod gitlab;

pub use github::finish;

use crate::git;
use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// How long a server counts as unknown before it is asked again.
const UNKNOWN: Duration = Duration::from_secs(60);

/// The end of a log says what went wrong.
const LOG: usize = 12_000;

/// What runs on the other side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    GitHub,
    GitLab,
    Gitea,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::GitHub, Kind::GitLab, Kind::Gitea];

    pub fn label(self) -> &'static str {
        match self {
            Kind::GitHub => "GitHub",
            Kind::GitLab => "GitLab",
            Kind::Gitea => "Gitea or Forgejo",
        }
    }

    /// How a pull request is written there.
    pub fn sign(self) -> char {
        match self {
            Kind::GitLab => '!',
            _ => '#',
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Open,
    Draft,
    Merged,
    Closed,
}

/// One of the list of a project.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Brief {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub head: String,
    pub url: String,
    pub draft: bool,
    /// In words, empty if nobody has to look.
    pub review: String,
    /// The day it was last touched.
    pub day: String,
}

/// What the list of sessions shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Badge {
    pub number: u64,
    pub url: String,
    pub state: State,
    pub failing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Outcome {
    Failed,
    Pending,
    Passed,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub outcome: Outcome,
    pub url: String,
}

/// A comment, a review, or a discussion of some lines.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Remark {
    pub author: String,
    /// All of a discussion, with the names of who answered.
    pub text: String,
    /// The same one by one.
    #[serde(default)]
    pub notes: Vec<Note>,
    pub place: Option<(String, Option<u64>)>,
    /// The line is one of the old file.
    #[serde(default)]
    pub old: bool,
    pub url: String,
    pub resolved: bool,
    /// What an answer goes to. Nothing if it can only be answered with a comment on everything.
    #[serde(default)]
    pub thread: Option<Thread>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Note {
    /// Empty if it cannot be changed from here.
    pub id: String,
    pub author: String,
    pub text: String,
    /// The person who is signed in wrote it.
    pub own: bool,
    /// Comments of HTML in it, which are not shown.
    pub hidden: String,
}

/// The text of a discussion in one piece.
fn in_one(notes: &[Note]) -> String {
    let mut text = String::new();
    for (n, note) in notes.iter().enumerate() {
        match n {
            0 => text += &note.text,
            _ => text += &format!("\n\n**{}:** {}", note.author, note.text),
        }
    }
    text
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    /// The service lets programs mark it as resolved.
    pub resolvable: bool,
}

/// Lines of the diff of a pull request, or a whole file of it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    pub path: String,
    /// The last line.
    pub line: Option<usize>,
    /// It is a line of the old file.
    pub old: bool,
    /// The first line if there are several, and whether that is one of the old file.
    pub start: Option<(bool, usize)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Comment,
    Approve,
    RequestChanges,
}

/// All that a person has to say about a pull request, sent at once.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Review {
    pub verdict: Verdict,
    pub text: String,
    pub comments: Vec<(Place, String)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pull {
    pub number: u64,
    pub title: String,
    #[serde(default)]
    pub body: String,
    pub url: String,
    pub state: State,
    pub base: String,
    pub head: String,
    /// The last commit that the server has, and how many are only here.
    #[serde(default)]
    pub commit: String,
    #[serde(default)]
    pub unpushed: usize,
    /// Why the discussions of lines are not among the remarks.
    #[serde(default)]
    pub unread: Option<String>,
    /// Approved, changes requested or review required, in words. Empty if nobody has to look.
    pub review: String,
    pub conflicts: bool,
    pub checks: Vec<Check>,
    pub remarks: Vec<Remark>,
    #[serde(default)]
    pub service: Kind,
}

impl Pull {
    pub fn badge(&self) -> Badge {
        Badge {
            number: self.number,
            url: self.url.clone(),
            state: self.state,
            failing: self.checks.iter().any(|c| c.outcome == Outcome::Failed),
        }
    }

    pub fn open(&self) -> bool {
        matches!(self.state, State::Open | State::Draft)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct New {
    pub title: String,
    pub body: String,
    pub base: String,
    /// Made from the current state if another branch is checked out.
    pub branch: String,
    /// The branch that was checked out when a person looked at the form.
    pub from: Option<String>,
    pub draft: bool,
}

/// What every service can do. The folder has been pushed where that is needed.
trait Service {
    fn find(&self, branch: &str) -> Result<Option<Pull>>;
    /// `None` if it is not there or not open any more.
    fn numbered(&self, number: u64) -> Result<Option<Pull>> {
        let brief = self.open()?.into_iter().find(|brief| brief.number == number);
        match brief {
            Some(brief) => self.find(&brief.head),
            None => Ok(None),
        }
    }
    /// The open ones, those that were touched last first.
    fn open(&self) -> Result<Vec<Brief>>;
    fn log_of(&self, check: &Check) -> Result<String>;
    fn default_branch(&self) -> Option<String>;
    fn create(&self, new: &New) -> Result<()>;
    fn merge(&self, number: u64, how: &str, commit: &str) -> Result<()>;
    /// `what` is ready, close or reopen.
    fn change(&self, number: u64, what: &str) -> Result<()>;
    fn check_out(&self, number: u64) -> Result<()>;
    fn diff(&self, number: u64) -> Result<String>;
    fn comment(&self, number: u64, commit: &str, at: Option<&Place>, text: &str) -> Result<()>;
    fn reply(&self, pull: &Pull, thread: &Thread, text: &str) -> Result<()>;
    fn resolve(&self, pull: &Pull, thread: &Thread, on: bool) -> Result<()>;
    /// Gives a comment of one's own another text, or deletes it.
    fn rewrite(&self, pull: &Pull, thread: &Thread, note: &str, text: Option<&str>) -> Result<()>;
    fn submit(&self, pull: &Pull, review: &Review) -> Result<()>;
}

/// How to reach a service that is not GitHub. The token is kept in the keyring.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Login {
    pub kind: Kind,
    /// With the scheme, such as `https://git.example.com`.
    pub address: String,
    #[serde(skip)]
    pub token: Option<String>,
}

/// By the name of the computer in the address of the repository.
static LOGINS: LazyLock<Mutex<HashMap<String, Login>>> = LazyLock::new(Default::default);
/// What was found out by asking.
type Found = HashMap<String, (Option<Kind>, Instant)>;
static FOUND: LazyLock<Mutex<Found>> = LazyLock::new(Default::default);

pub fn use_login(host: &str, login: Option<Login>) {
    let mut logins = LOGINS.lock().expect("not poisoned");
    match login {
        Some(login) => logins.insert(host.into(), login),
        None => logins.remove(host),
    };
}

/// Where the repository of a folder is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Site {
    pub host: String,
    pub kind: Option<Kind>,
    pub address: String,
    pub signed_in: bool,
    /// Group and name.
    path: String,
    remote: String,
}

impl Site {
    /// Where a person makes a token.
    pub fn token_page(&self, kind: Kind, address: &str) -> Option<String> {
        let address = address.trim_end_matches('/');
        match kind {
            Kind::GitHub => None,
            Kind::GitLab => Some(format!(
                "{address}/-/user_settings/personal_access_tokens?name=debil&scopes=api"
            )),
            Kind::Gitea => Some(format!("{address}/user/settings/applications")),
        }
    }
}

/// Address, host and path of a repository, from what `git remote` has.
fn split(url: &str) -> Option<(String, String, String)> {
    let clean = |path: &str| {
        let path = path.trim_matches('/');
        path.strip_suffix(".git").unwrap_or(path).to_owned()
    };
    let (scheme, rest) = match url.split_once("://") {
        Some(parts) => parts,
        None => {
            // `git@host:group/name`, but not a folder or `C:\\`.
            let (host, path) = url.split_once(':')?;
            if host.contains('/') || host.len() < 2 {
                return None;
            }
            let host = host.rsplit('@').next()?.to_lowercase();
            return Some((format!("https://{host}"), host, clean(path)));
        }
    };
    let (place, path) = rest.split_once('/')?;
    let place = place.rsplit('@').next()?.to_lowercase();
    match scheme {
        "https" | "http" => Some((format!("{scheme}://{place}"), place, clean(path))),
        "ssh" | "git" | "git+ssh" => {
            // That port is not the one of the web pages.
            let host = place.split(':').next()?.to_owned();
            Some((format!("https://{host}"), host, clean(path)))
        }
        _ => None,
    }
}

fn host_of(url: &str) -> Option<String> {
    split(url).map(|(_, host, _)| host)
}

fn client() -> Result<reqwest::blocking::Client> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?;
    Ok(client)
}

/// Which service answers at an address. Only its public pages are asked.
fn probe(address: &str) -> Option<Kind> {
    let ask = |path: &str| {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(8))
            .build()
            .ok()?;
        client.get(format!("{address}{path}")).send().ok()
    };
    if let Some(answer) = ask("/api/v1/version")
        && answer.status().is_success()
        && let Ok(value) = answer.json::<serde_json::Value>()
        && value["version"].is_string()
    {
        return Some(Kind::Gitea);
    }
    let answer = ask("/api/v4/version")?;
    let gitlab = answer.headers().keys().any(|k| k.as_str().starts_with("x-gitlab"))
        || answer.status() == 401 && answer.text().is_ok_and(|t| t.contains("401 Unauthorized"));
    gitlab.then_some(Kind::GitLab)
}

/// Where the pull requests of a folder are, as far as that is known.
pub fn site(dir: &Path) -> Result<Site> {
    let remote = git::remotes(dir).into_iter().next().context(
        "This folder has no remote repository. Add one with `git remote add`.",
    )?;
    let url = git::remote_url(dir, &remote).unwrap_or_default();
    let Some((address, host, path)) = split(&url) else {
        // `gh` has its own ways to find out.
        return Ok(Site {
            kind: Some(Kind::GitHub),
            remote,
            ..Site::default()
        });
    };
    let login = LOGINS.lock().expect("not poisoned").get(&host).cloned();
    let known = match host.as_str() {
        "github.com" | "ssh.github.com" => Some(Kind::GitHub),
        "gitlab.com" => Some(Kind::GitLab),
        "codeberg.org" | "gitea.com" => Some(Kind::Gitea),
        host if host.ends_with(".ghe.com") => Some(Kind::GitHub),
        _ => None,
    };
    let kind = match login.as_ref().map(|l| l.kind).or(known) {
        Some(kind) => Some(kind),
        None => {
            let found = FOUND.lock().expect("not poisoned").get(&host).cloned();
            // Nothing found may only mean that there was no network then.
            let found = found.filter(|(kind, at)| kind.is_some() || at.elapsed() < UNKNOWN);
            match found {
                Some((kind, _)) => kind,
                None => {
                    let kind = match github::knows(&host) {
                        true => Some(Kind::GitHub),
                        false => probe(&address),
                    };
                    let found = (kind, Instant::now());
                    FOUND.lock().expect("not poisoned").insert(host.clone(), found);
                    kind
                }
            }
        }
    };
    Ok(Site {
        kind,
        signed_in: login.as_ref().is_some_and(|l| l.token.is_some()),
        address: login.map(|l| l.address).filter(|a| !a.is_empty()).unwrap_or(address),
        host,
        path,
        remote,
    })
}

/// Checks a token before it is kept.
pub fn check_login(login: &Login) -> Result<()> {
    ensure!(
        login.address.starts_with("https://") || login.address.starts_with("http://"),
        "The address has to start with https:// or http://."
    );
    let token = login.token.as_deref().unwrap_or_default();
    match login.kind {
        Kind::GitHub => bail!("GitHub works through its own program. Run `gh auth login`."),
        Kind::GitLab => gitlab::check(&login.address, token),
        Kind::Gitea => gitea::check(&login.address, token),
    }
}

/// Runs something with the service of a folder.
fn with<T>(dir: &Path, run: impl FnOnce(&dyn Service) -> Result<T>) -> Result<T> {
    let site = site(dir)?;
    let token = || {
        let logins = LOGINS.lock().expect("not poisoned");
        let token = logins.get(&site.host).and_then(|l| l.token.clone());
        token.with_context(|| format!("Sign in to {} to work with pull requests.", site.host))
    };
    match site.kind {
        Some(Kind::GitHub) => run(&github::GitHub(dir)),
        Some(Kind::GitLab) => run(&gitlab::GitLab::new(dir, &site, &token()?)?),
        Some(Kind::Gitea) => run(&gitea::Gitea::new(dir, &site, &token()?)?),
        None => bail!(
            "It is not known what service {} is. Sign in to it to work with pull requests.",
            site.host
        ),
    }
}

/// The server a folder is on, if it has to do the work itself: only there is `gh`. Tokens stay on
/// this computer, so the other services are asked from here.
fn elsewhere(dir: &Path) -> Option<crate::host::Host> {
    let host = crate::host::of(dir)?;
    // One that is not known here may be known to the `gh` over there.
    let ours = site(dir).is_ok_and(|s| matches!(s.kind, Some(Kind::GitLab | Kind::Gitea)));
    (!ours).then_some(host)
}

fn end_of(text: &str) -> String {
    let from = text.len().saturating_sub(LOG);
    let from = (from..text.len()).find(|i| text.is_char_boundary(*i));
    text[from.unwrap_or(0)..].trim().to_owned()
}

/// Text without what GitHub hides or bots add around it.
fn readable(body: &str) -> String {
    let mut text = String::new();
    let mut rest = body;
    while let Some((before, after)) = rest.split_once("<!--") {
        text.push_str(before);
        rest = after.split_once("-->").map_or("", |(_, tail)| tail);
    }
    text.push_str(rest);
    text.trim().to_owned()
}

const MOVED: &str = "Nothing was sent, because there are new commits. Look at them and send it again.";

/// What [`readable`] leaves out. It has to be there again after a change.
fn hidden(body: &str) -> String {
    let parts = body.split("<!--").skip(1);
    let parts = parts.filter_map(|part| part.split_once("-->"));
    parts.map(|(inside, _)| format!("\n\n<!--{inside}-->")).collect()
}

/// The number in the name of a branch that was made here for a pull request.
fn fetched(dir: &Path, branch: &str, start: &str) -> Option<u64> {
    let number = branch.strip_prefix(start)?.parse().ok()?;
    git::is_fetched(dir, branch).then_some(number)
}

/// The pull request of the branch that is checked out, if there is one.
pub fn find(dir: &Path) -> Result<Option<Pull>> {
    if let Some(host) = elsewhere(dir) {
        return host.call("pull.find", (dir,));
    }
    // Without a name a server may answer with any pull request at all.
    let Some(branch) = git::branch(dir).filter(|branch| !branch.is_empty()) else {
        return Ok(None);
    };
    let Some(pull) = with(dir, |service| service.find(&branch))? else {
        return Ok(None);
    };
    Ok(Some(Pull {
        unpushed: git::since(dir, &pull.commit).unwrap_or_default(),
        ..pull
    }))
}

/// One of the open ones, whatever is checked out.
pub fn numbered(dir: &Path, number: u64) -> Result<Option<Pull>> {
    with(dir, |service| service.numbered(number))
}

/// The open pull requests of the project.
pub fn open(dir: &Path) -> Result<Vec<Brief>> {
    if let Some(host) = elsewhere(dir) {
        return host.call("pull.open", (dir,));
    }
    with(dir, |service| service.open())
}

fn day(time: &serde_json::Value) -> String {
    time.as_str().unwrap_or_default().chars().take(10).collect()
}

/// The end of what a failed check wrote.
pub fn log_of(dir: &Path, check: &Check) -> Result<String> {
    if let Some(host) = elsewhere(dir) {
        return host.call("pull.log_of", (dir, check));
    }
    with(dir, |service| service.log_of(check))
}

/// The branch a pull request would go into.
pub fn default_branch(dir: &Path) -> Option<String> {
    let remote = git::remotes(dir).into_iter().next()?;
    if let Some(branch) = git::remote_head(dir, &remote) {
        return Some(branch);
    }
    if let Some(host) = elsewhere(dir) {
        return host.call("pull.default_branch", (dir,)).unwrap_or_default();
    }
    with(dir, |service| Ok(service.default_branch())).ok()?
}

/// A branch that everybody works from. Nothing is pushed to it without a pull request.
fn is_main(dir: &Path, branch: &str) -> bool {
    match default_branch(dir) {
        Some(main) => main == branch,
        None => matches!(branch, "main" | "master" | "trunk"),
    }
}

/// Pushes the branch and opens a pull request for it.
pub fn create(dir: &Path, new: &New) -> Result<()> {
    if let Some(host) = elsewhere(dir) {
        return host.call("pull.create", (dir, new));
    }
    ensure!(new.branch != new.base, "The branch cannot go into itself.");
    let now = git::branch(dir);
    if now != new.from {
        let now = match &now {
            Some(now) => format!("on the branch {now}"),
            None => "on no branch".into(),
        };
        bail!("The folder is {now} now. Look at the commits again.");
    }
    ensure!(
        !is_main(dir, &new.branch),
        "Nothing was pushed: {} is the main branch, and everybody would get the commits at once.",
        new.branch
    );
    if now.as_deref() != Some(new.branch.as_str()) {
        git::new_branch(dir, &new.branch)?;
    }
    let remotes = git::remotes(dir);
    let remote = remotes.first().context("This folder has no remote.")?;
    git::push(dir, remote, &new.branch)?;
    with(dir, |service| service.create(new))
}

/// `how` is squash, merge or rebase. Fails if the server has other commits than `commit`,
/// the last one that a person looked at.
pub fn merge(dir: &Path, number: u64, how: &str, commit: &str) -> Result<()> {
    if let Some(host) = elsewhere(dir) {
        return host.call("pull.merge", (dir, number, how, commit));
    }
    with(dir, |service| service.merge(number, how, commit))
}

/// `what` is ready, close, reopen or checkout.
pub fn change(dir: &Path, number: u64, what: &str) -> Result<()> {
    if let Some(host) = elsewhere(dir) {
        return host.call("pull.change", (dir, number, what));
    }
    with(dir, |service| match what {
        "checkout" => service.check_out(number),
        what => service.change(number, what),
    })
}

/// What a pull request changes, as the server has it.
pub fn diff(dir: &Path, number: u64) -> Result<String> {
    if let Some(host) = elsewhere(dir) {
        return host.call("pull.diff", (dir, number));
    }
    with(dir, |service| service.diff(number))
}

/// Says something about a line, or about everything.
pub fn comment(dir: &Path, pull: &Pull, at: Option<&Place>, text: &str) -> Result<()> {
    if let Some(host) = elsewhere(dir) {
        return host.call("pull.comment", (dir, pull, at, text));
    }
    with(dir, |service| service.comment(pull.number, &pull.commit, at, text))
}

/// Answers in a discussion.
pub fn reply(dir: &Path, pull: &Pull, thread: &Thread, text: &str) -> Result<()> {
    if let Some(host) = elsewhere(dir) {
        return host.call("pull.reply", (dir, pull, thread, text));
    }
    with(dir, |service| service.reply(pull, thread, text))
}

pub fn resolve(dir: &Path, pull: &Pull, thread: &Thread, on: bool) -> Result<()> {
    if let Some(host) = elsewhere(dir) {
        return host.call("pull.resolve", (dir, pull, thread, on));
    }
    with(dir, |service| service.resolve(pull, thread, on))
}

pub fn rewrite(dir: &Path, pull: &Pull, thread: &Thread, note: &str, text: Option<&str>) -> Result<()> {
    if let Some(host) = elsewhere(dir) {
        return host.call("pull.rewrite", (dir, pull, thread, note, text));
    }
    let mut notes = pull.remarks.iter().flat_map(|remark| &remark.notes);
    let hidden = notes.find(|other| other.id == note).map_or("", |other| &other.hidden);
    let text = text.map(|text| text.to_owned() + hidden);
    with(dir, |service| service.rewrite(pull, thread, note, text.as_deref()))
}

/// Sends a whole review.
pub fn submit(dir: &Path, pull: &Pull, review: &Review) -> Result<()> {
    if let Some(host) = elsewhere(dir) {
        return host.call("pull.submit", (dir, pull, review));
    }
    with(dir, |service| service.submit(pull, review))
}

/// Sends new commits to the pull request of the branch.
pub fn push(dir: &Path) -> Result<()> {
    if let Some(host) = crate::host::of(dir) {
        return host.call("pull.push", (dir,));
    }
    git::push_on(dir)
}

/// Gets the commits of a pull request and switches to them.
fn switch_to(dir: &Path, site: &Site, from: &str, branch: &str) -> Result<()> {
    git::switch_to_fetched(dir, &site.remote, from, branch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn never_pushes_to_the_main_branch() {
        let dir = git::tests::repo();
        let p = dir.path();
        let run = |dir: &Path, args: &[&str]| {
            let done = Command::new("git").arg("-C").arg(dir).args(args).output();
            let done = done.unwrap();
            assert!(done.status.success(), "{args:?}");
            String::from_utf8(done.stdout).unwrap().trim().to_owned()
        };
        std::fs::write(p.join("a"), "1").unwrap();
        git::commit_all(p, "first").unwrap();
        let far = tempfile::tempdir().unwrap();
        run(far.path(), &["init", "-q", "--bare", "-b", "main"]);
        run(
            p,
            &["remote", "add", "origin", &far.path().to_string_lossy()],
        );
        run(p, &["push", "-q", "-u", "origin", "main"]);
        run(p, &["remote", "set-head", "origin", "main"]);
        std::fs::write(p.join("a"), "2").unwrap();
        git::commit_all(p, "second").unwrap();
        let first = run(far.path(), &["rev-parse", "main"]);
        let new = |branch: &str, from: &str| New {
            title: "T".into(),
            body: String::new(),
            base: "develop".into(),
            branch: branch.into(),
            from: Some(from.into()),
            draft: false,
        };
        let error = create(p, &new("main", "main")).unwrap_err().to_string();
        assert!(error.contains("main branch"), "{error}");
        let error = create(p, &new("fix", "other")).unwrap_err().to_string();
        assert!(error.contains("on the branch main now"), "{error}");
        assert_eq!(run(far.path(), &["rev-parse", "main"]), first);
        assert_eq!(git::since(p, &first), Some(1));
        run(p, &["switch", "-q", "-c", "fix"]);
        push(p).unwrap();
        std::fs::write(p.join("a"), "3").unwrap();
        git::commit_all(p, "third").unwrap();
        push(p).unwrap();
        let last = run(p, &["rev-parse", "HEAD"]);
        assert_eq!(run(far.path(), &["rev-parse", "fix"]), last);
        assert_eq!(run(far.path(), &["rev-parse", "main"]), first);
    }

    #[test]
    fn addresses_of_repositories_are_understood() {
        let parts = |url: &str| split(url).map(|(a, _, p)| format!("{a} {p}"));
        for (url, expected) in [
            ("git@gitlab.com:group/sub/name.git", "https://gitlab.com group/sub/name"),
            ("ssh://git@git.example.com:2222/a/b.git", "https://git.example.com a/b"),
            ("https://user:secret@Git.example.com:8443/a/b", "https://git.example.com:8443 a/b"),
            ("http://127.0.0.1:3000/a/b.git/", "http://127.0.0.1:3000 a/b"),
        ] {
            assert_eq!(parts(url).as_deref(), Some(expected), "{url}");
        }
        for url in ["/srv/git/a.git", "../a", "C:\\a\\b", "file:///srv/a.git", ""] {
            assert_eq!(parts(url), None, "{url}");
        }
    }

    #[test]
    fn what_is_not_shown_of_a_comment_is_kept() {
        let body = "Fix it<!-- bot:42 --> now";
        assert_eq!(readable(body), "Fix it now");
        assert_eq!(hidden(body), "\n\n<!-- bot:42 -->");
        assert_eq!(hidden("a <!-- never closed"), "");
    }
}
