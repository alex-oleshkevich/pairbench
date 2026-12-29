//! Pull requests on Gitea and Forgejo. There is a library for Forgejo, but it knows neither the
//! discussions of Gitea nor how to resolve them, and refuses answers with fields it has not seen.

use super::*;
use reqwest::Method;
use serde_json::{Value, json};

pub struct Gitea<'a> {
    dir: &'a Path,
    site: Site,
    client: reqwest::blocking::Client,
    token: String,
}

/// The end of the chain says what is wrong, such as a name that nobody knows.
fn cause(error: &dyn std::error::Error) -> String {
    let mut last = error;
    while let Some(next) = last.source() {
        last = next;
    }
    last.to_string()
}

fn ask(
    client: &reqwest::blocking::Client,
    (address, token): (&str, &str),
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Result<String> {
    let address = address.trim_end_matches('/');
    let mut request = client
        .request(method, format!("{address}/api/v1/{path}"))
        .header("Authorization", format!("token {token}"));
    if let Some(body) = body {
        request = request.json(&body);
    }
    let answer = request
        .send()
        .map_err(|e| anyhow::anyhow!("{address} did not answer: {}", cause(&e)))?;
    let status = answer.status();
    let text = answer.text()?;
    if status.is_success() {
        return Ok(text);
    }
    let value: Value = serde_json::from_str(&text).unwrap_or_default();
    let said = value["message"].as_str().unwrap_or_default();
    match status.as_u16() {
        401 => bail!("{address} does not accept the token. Sign in again."),
        403 => bail!("The token may not do this: {said}"),
        404 => bail!("{address} does not have this, or the token may not see it."),
        409 if said.is_empty() => bail!("There is a conflict."),
        _ if said.is_empty() => bail!("{address} answered with {status}"),
        _ => bail!("{said}"),
    }
}

pub fn check(address: &str, token: &str) -> Result<()> {
    ask(&client()?, (address, token), Method::GET, "user", None).map(drop)
}

/// A line that is discussed: its file, whether it is one of the old file, and its number.
type Line = (String, bool, u64);

/// The remarks of the reviews of a pull request. All that is said about one line is one discussion.
///
/// `me` is the name of the person who is signed in.
fn remarks(
    reviews: &[(Value, Vec<Value>)],
    comments: &[Value],
    resolvable: bool,
    me: &str,
) -> Vec<Remark> {
    let text = |value: &Value, key: &str| value[key].as_str().unwrap_or_default().to_owned();
    let author = |value: &Value| match value["user"]["login"].as_str() {
        Some(name) => name.to_owned(),
        None => "someone".into(),
    };
    let mut threads: Vec<(Line, Remark)> = Vec::new();
    let mut all: Vec<&Value> = reviews.iter().flat_map(|(_, c)| c).collect();
    all.sort_by_key(|c| c["id"].as_u64());
    for comment in all {
        let number = |key: &str| comment[key].as_u64().filter(|n| *n > 0);
        let old = number("position").is_none() && number("original_position").is_some();
        let line = number("position").or(number("original_position"));
        let at = (text(comment, "path"), old, line.unwrap_or(0));
        let author = author(comment);
        let note = Note {
            id: comment["id"].to_string(),
            own: author == me,
            text: readable(&text(comment, "body")),
            hidden: hidden(&text(comment, "body")),
            author,
        };
        let resolved = !comment["resolver"].is_null();
        if let Some((_, thread)) = threads.iter_mut().find(|(place, _)| *place == at) {
            thread.notes.push(note);
            thread.text = in_one(&thread.notes);
            thread.resolved |= resolved;
            continue;
        }
        let remark = Remark {
            author: note.author.clone(),
            text: note.text.clone(),
            notes: vec![note],
            place: Some((at.0.clone(), line)),
            old,
            url: text(comment, "html_url"),
            resolved,
            thread: comment["id"].as_u64().map(|id| Thread {
                id: id.to_string(),
                resolvable,
            }),
        };
        threads.push((at, remark));
    }
    let mut remarks: Vec<Remark> = threads.into_iter().map(|(_, r)| r).collect();
    for said in reviews.iter().map(|(r, _)| r).chain(comments) {
        let body = readable(&text(said, "body"));
        if !body.is_empty() {
            remarks.push(Remark {
                author: author(said),
                text: body,
                notes: vec![],
                place: None,
                old: false,
                url: text(said, "html_url"),
                resolved: false,
                thread: None,
            });
        }
    }
    remarks
}

impl<'a> Gitea<'a> {
    pub fn new(dir: &'a Path, site: &Site, token: &str) -> Result<Self> {
        Ok(Self {
            dir,
            site: site.clone(),
            client: client()?,
            token: token.into(),
        })
    }

    fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let path = format!("repos/{}/{path}", self.site.path);
        let to = (self.site.address.as_str(), self.token.as_str());
        let text = ask(&self.client, to, method, &path, body)?;
        Ok(match text.trim() {
            "" => Value::Null,
            text => serde_json::from_str(text).context("An answer could not be read")?,
        })
    }

    fn get(&self, path: &str) -> Result<Value> {
        self.call(Method::GET, path, None)
    }

    /// All pages of a list.
    fn list(&self, path: &str) -> Result<Vec<Value>> {
        let mut all: Vec<Value> = Vec::new();
        let sign = if path.contains('?') { '&' } else { '?' };
        for page in 1..=20 {
            let next = self.get(&format!("{path}{sign}limit=50&page={page}"))?;
            let next = next.as_array().cloned().unwrap_or_default();
            // Some lists have no pages and are the same every time.
            let known = next.first().is_some_and(|n| all.first() == Some(n));
            if next.is_empty() || known {
                break;
            }
            all.extend(next);
        }
        Ok(all)
    }

    /// Forgejo has no way to do some things with discussions.
    fn has_threads(&self) -> bool {
        let to = (self.site.address.as_str(), self.token.as_str());
        let version = ask(&self.client, to, Method::GET, "version", None);
        let version = version.unwrap_or_default();
        // Forgejo says which Gitea it is like.
        if version.contains("gitea-") {
            return false;
        }
        let value: Value = serde_json::from_str(&version).unwrap_or_default();
        let mut parts = value["version"].as_str().unwrap_or_default().split('.');
        let mut number = || parts.next().and_then(|n| n.parse::<u32>().ok()).unwrap_or(0);
        (number(), number()) >= (1, 26)
    }

    fn read(&self, value: &Value) -> Result<Pull> {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let number = value["number"].as_u64().context("no pull request")?;
        let commit = text(&value["head"]["sha"]);
        let mut checks: Vec<Check> = self
            .list(&format!("commits/{commit}/statuses?sort=recentupdate"))
            .unwrap_or_default()
            .iter()
            .fold(Vec::new(), |mut checks: Vec<Check>, status| {
                let name = text(&status["context"]);
                // The newest comes first.
                if !checks.iter().any(|c| c.name == name) {
                    checks.push(Check {
                        name,
                        outcome: match status["status"].as_str() {
                            Some("success" | "warning") => Outcome::Passed,
                            Some("pending") => Outcome::Pending,
                            Some("skipped") => Outcome::Skipped,
                            _ => Outcome::Failed,
                        },
                        url: text(&status["target_url"]),
                    });
                }
                checks
            });
        checks.sort_by(|a, b| (a.outcome, &a.name).cmp(&(b.outcome, &b.name)));
        let to = (self.site.address.as_str(), self.token.as_str());
        let me = ask(&self.client, to, Method::GET, "user", None).unwrap_or_default();
        let me = serde_json::from_str::<Value>(&me).unwrap_or_default();
        let me = text(&me["login"]);
        let mut unread = None;
        let mut reviews = Vec::new();
        for review in self.list(&format!("pulls/{number}/reviews"))? {
            let comments = match review["comments_count"].as_u64() {
                Some(0) => Ok(vec![]),
                _ => self.list(&format!("pulls/{number}/reviews/{}/comments", review["id"])),
            };
            match comments {
                Ok(comments) => reviews.push((review, comments)),
                Err(error) => unread = Some(format!("{error:#}")),
            }
        }
        // The last word of each reviewer counts.
        let mut words: HashMap<String, String> = HashMap::new();
        for (review, _) in reviews.iter().filter(|(r, _)| r["dismissed"] != true) {
            let state = text(&review["state"]);
            if matches!(&*state, "APPROVED" | "REQUEST_CHANGES") {
                words.insert(text(&review["user"]["login"]), state);
            }
        }
        let said = |word: &str| words.values().any(|w| w == word);
        let review = match (said("REQUEST_CHANGES"), said("APPROVED")) {
            (true, _) => "Changes requested",
            (_, true) => "Approved",
            _ if value["requested_reviewers"].as_array().is_some_and(|r| !r.is_empty()) => {
                "Review required"
            }
            _ => "",
        };
        let comments = self.list(&format!("issues/{number}/comments"))?;
        let state = match text(&value["state"]).as_str() {
            _ if value["merged"] == true => State::Merged,
            "closed" => State::Closed,
            _ if value["draft"] == true => State::Draft,
            _ => State::Open,
        };
        Ok(Pull {
            number,
            title: text(&value["title"]),
            body: readable(&text(&value["body"])),
            url: text(&value["html_url"]),
            state,
            base: text(&value["base"]["ref"]),
            head: text(&value["head"]["ref"]),
            commit,
            unpushed: 0,
            unread,
            review: review.into(),
            conflicts: state == State::Open && value["mergeable"] == false,
            checks,
            remarks: remarks(&reviews, &comments, self.has_threads(), &me),
            service: Kind::Gitea,
        })
    }

    /// Titles that begin like this are drafts.
    fn retitle(&self, number: u64) -> Result<()> {
        let value = self.get(&format!("pulls/{number}"))?;
        let title = value["title"].as_str().unwrap_or_default();
        let lower = title.to_lowercase();
        let start = ["wip:", "[wip]", "draft:"]
            .into_iter()
            .find(|start| lower.starts_with(start));
        let start = start.context("The title does not say that it is a draft.")?;
        let title = title[start.len()..].trim();
        self.edit(number, json!({ "title": title }))
    }

    fn edit(&self, number: u64, body: Value) -> Result<()> {
        self.call(Method::PATCH, &format!("pulls/{number}"), Some(body))
            .map(drop)
    }

    fn review(&self, number: u64, commit: &str, comment: Value) -> Result<()> {
        let body = json!({ "event": "COMMENT", "commit_id": commit, "comments": [comment] });
        self.call(Method::POST, &format!("pulls/{number}/reviews"), Some(body))
            .map(drop)
    }
}

impl Service for Gitea<'_> {
    fn find(&self, branch: &str) -> Result<Option<Pull>> {
        let number = super::fetched(self.dir, branch, "pull-");
        if let Some(value) = number.and_then(|n| self.get(&format!("pulls/{n}")).ok()) {
            return self.read(&value).map(Some);
        }
        // Somebody else's copy of the project may have a branch of the same name.
        let ours = |p: &&Value| {
            let (head, base) = (&p["head"], &p["base"]);
            head["ref"] == branch
                && (head["repo_id"] == base["repo_id"]
                    || head["sha"].as_str().is_some_and(|sha| git::contains(self.dir, branch, sha)))
        };
        // An open one wins over those from before.
        let mut last = None;
        for state in ["open", "closed"] {
            for page in 1..=10 {
                let path = format!("pulls?state={state}&sort=recentupdate&limit=50&page={page}");
                let list = self.get(&path)?;
                let list = list.as_array().cloned().unwrap_or_default();
                last = list.iter().find(ours).cloned();
                if last.is_some() || list.len() < 50 {
                    break;
                }
            }
            if last.is_some() {
                break;
            }
        }
        let Some(found) = last else { return Ok(None) };
        let number = &found["number"];
        self.read(&self.get(&format!("pulls/{number}"))?).map(Some)
    }

    fn open(&self) -> Result<Vec<Brief>> {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let list = self.get("pulls?state=open&sort=recentupdate&limit=50")?;
        let brief = |value: &Value| Brief {
            number: value["number"].as_u64().unwrap_or_default(),
            title: text(&value["title"]),
            author: text(&value["user"]["login"]),
            head: text(&value["head"]["ref"]),
            url: text(&value["html_url"]),
            draft: value["draft"] == true,
            review: String::new(),
            day: day(&value["updated_at"]),
        };
        Ok(list.as_array().into_iter().flatten().map(brief).collect())
    }

    fn log_of(&self, _: &Check) -> Result<String> {
        bail!("this service does not hand out logs")
    }

    fn default_branch(&self) -> Option<String> {
        let to = (self.site.address.as_str(), self.token.as_str());
        let path = format!("repos/{}", self.site.path);
        let text = ask(&self.client, to, Method::GET, &path, None).ok()?;
        let value: Value = serde_json::from_str(&text).ok()?;
        Some(value["default_branch"].as_str()?.to_owned())
    }

    fn create(&self, new: &New) -> Result<()> {
        let title = match new.draft {
            true => format!("WIP: {}", new.title),
            false => new.title.clone(),
        };
        let body = json!({
            "title": title, "body": new.body, "base": new.base, "head": new.branch
        });
        self.call(Method::POST, "pulls", Some(body)).map(drop)
    }

    fn merge(&self, number: u64, how: &str, commit: &str) -> Result<()> {
        let body = json!({ "Do": how, "head_commit_id": commit });
        self.call(Method::POST, &format!("pulls/{number}/merge"), Some(body))
            .map(drop)
    }

    fn change(&self, number: u64, what: &str) -> Result<()> {
        match what {
            "ready" => self.retitle(number),
            "close" => self.edit(number, json!({ "state": "closed" })),
            "reopen" => self.edit(number, json!({ "state": "open" })),
            other => bail!("{other} is not known"),
        }
    }

    fn check_out(&self, number: u64) -> Result<()> {
        let value = self.get(&format!("pulls/{number}"))?;
        let head = &value["head"];
        let same = head["repo_id"] == value["base"]["repo_id"];
        match head["ref"].as_str().filter(|_| same) {
            Some(branch) => {
                switch_to(self.dir, &self.site, &format!("refs/heads/{branch}"), branch)
            }
            None => {
                let from = format!("refs/pull/{number}/head");
                switch_to(self.dir, &self.site, &from, &format!("pull-{number}"))
            }
        }
    }

    fn diff(&self, number: u64) -> Result<String> {
        let to = (self.site.address.as_str(), self.token.as_str());
        let path = format!("repos/{}/pulls/{number}.diff", self.site.path);
        ask(&self.client, to, Method::GET, &path, None)
    }

    fn comment(&self, number: u64, commit: &str, at: Option<&Place>, text: &str) -> Result<()> {
        let Some(at) = at else {
            let path = format!("issues/{number}/comments");
            let body = json!({ "body": text });
            return self.call(Method::POST, &path, Some(body)).map(drop);
        };
        match placed(at, text) {
            Some(comment) => self.review(number, commit, comment),
            // Whole files cannot have comments there.
            None => self.comment(number, commit, None, &format!("`{}`: {text}", at.path)),
        }
    }

    fn reply(&self, pull: &Pull, thread: &Thread, text: &str) -> Result<()> {
        let number = pull.number;
        if thread.resolvable {
            let path = format!("pulls/{number}/comments/{}/replies", thread.id);
            let body = json!({ "body": text });
            return self.call(Method::POST, &path, Some(body)).map(drop);
        }
        // A comment on the same line joins the discussion there.
        let same = |r: &&Remark| r.thread.as_ref().is_some_and(|t| t.id == thread.id);
        let remark = pull.remarks.iter().find(same);
        let place = remark.and_then(|r| Some((r.place.clone()?, r.old)));
        let ((path, line), old) = place.context("this discussion is not there any more")?;
        let line = line.context("The line is gone, so this can only be answered on the web.")?;
        let at = Place {
            path,
            old,
            line: Some(line as usize),
            start: None,
        };
        self.comment(number, &pull.commit, Some(&at), text)
    }

    fn resolve(&self, _: &Pull, thread: &Thread, on: bool) -> Result<()> {
        ensure!(
            thread.resolvable,
            "This server only lets people resolve discussions on the web."
        );
        let what = if on { "resolve" } else { "unresolve" };
        let path = format!("pulls/comments/{}/{what}", thread.id);
        self.call(Method::POST, &path, None).map(drop)
    }

    fn rewrite(&self, _: &Pull, _: &Thread, note: &str, text: Option<&str>) -> Result<()> {
        let path = format!("issues/comments/{note}");
        match text {
            Some(text) => self.call(Method::PATCH, &path, Some(json!({ "body": text }))),
            None => self.call(Method::DELETE, &path, None),
        }
        .map(drop)
    }

    fn submit(&self, pull: &Pull, review: &Review) -> Result<()> {
        let now = self.get(&format!("pulls/{}", pull.number))?;
        ensure!(now["head"]["sha"] == pull.commit, "{MOVED}");
        let mut text = review.text.clone();
        let mut comments = Vec::new();
        for (at, said) in &review.comments {
            match placed(at, said) {
                Some(comment) => comments.push(comment),
                None => text += &format!("\n\n`{}`: {said}", at.path),
            }
        }
        let body = json!({
            "event": match review.verdict {
                Verdict::Comment => "COMMENT",
                Verdict::Approve => "APPROVED",
                Verdict::RequestChanges => "REQUEST_CHANGES",
            },
            "commit_id": pull.commit,
            "body": text.trim(),
            "comments": comments,
        });
        let path = format!("pulls/{}/reviews", pull.number);
        self.call(Method::POST, &path, Some(body)).map(drop)
    }
}

/// A comment the way Gitea wants its place. It knows no comments on several lines.
fn placed(at: &Place, text: &str) -> Option<Value> {
    let line = at.line?;
    let side = if at.old { "old_position" } else { "new_position" };
    let text = match at.start {
        Some((_, start)) => format!("Lines {start}–{line}: {text}"),
        None => text.to_owned(),
    };
    let mut comment = json!({ "path": at.path, "body": text });
    comment[side] = json!(line);
    Some(comment)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_about_a_line_is_one_discussion() {
        // Shaped like the answers of Gitea 28 and Forgejo 15.
        let comment = |id: u64, new: u64, old: u64, body: &str, resolver: Value| {
            json!({ "id": id, "body": body, "user": { "login": "rev" }, "path": "a.py",
                "position": new, "original_position": old, "resolver": resolver, "html_url": "u" })
        };
        let reviews = [
            (
                json!({ "body": "Please fix", "user": { "login": "rev" } }),
                vec![
                    comment(3, 0, 6, "Why?", Value::Null),
                    comment(2, 6, 0, "Zero?", Value::Null),
                ],
            ),
            (
                json!({ "body": "", "user": null }),
                vec![comment(5, 6, 0, "Yes", json!({ "login": "boss" }))],
            ),
        ];
        let comments = [json!({ "body": "<!-- x --> Nice", "user": { "login": "ann" } })];
        let all = remarks(&reviews, &comments, true, "rev");
        assert_eq!(all.len(), 4);
        assert_eq!(all[0].text, "Zero?\n\n**rev:** Yes");
        assert!(all[0].notes.iter().all(|n| n.own) && all[0].notes[1].id == "5");
        assert!(all[0].resolved && !all[0].old && !all[1].resolved && all[1].old);
        assert_eq!(all[1].place, Some(("a.py".into(), Some(6))));
        assert_eq!(all[0].thread.as_ref().unwrap().id, "2");
        assert_eq!((all[2].text.as_str(), all[3].text.as_str()), ("Please fix", "Nice"));
    }
}
