//! Merge requests on GitLab, through the `gitlab` library.

use super::*;
use ::gitlab::Gitlab;
use ::gitlab::api::{Endpoint, FormParams, Query as _, QueryParams, raw};
use http::Method;
use serde_json::Value;
use std::borrow::Cow;

pub struct GitLab<'a> {
    dir: &'a Path,
    site: Site,
    client: Gitlab,
}

/// One request. The library describes most of them, but not how to answer in discussions.
struct Ask {
    method: Method,
    path: String,
    query: Vec<(&'static str, String)>,
    body: Vec<(&'static str, String)>,
}

impl Endpoint for Ask {
    fn method(&self) -> Method {
        self.method.clone()
    }

    fn endpoint(&self) -> Cow<'static, str> {
        self.path.clone().into()
    }

    fn parameters(&self) -> QueryParams<'_> {
        let mut params = QueryParams::default();
        for (name, value) in &self.query {
            params.push(*name, value.as_str());
        }
        params
    }

    fn body(&self) -> Result<Option<(&'static str, Vec<u8>)>, ::gitlab::api::BodyError> {
        let mut params = FormParams::default();
        for (name, value) in &self.body {
            params.push(*name, value.as_str());
        }
        params.into_body()
    }
}

fn connect(address: &str, token: &str) -> Result<Gitlab> {
    let host = address.split_once("://").map_or(address, |(_, host)| host);
    let host = host.trim_end_matches('/');
    let client = match address.starts_with("http://") {
        true => Gitlab::new_insecure(host, token),
        false => Gitlab::new(host, token),
    };
    client.map_err(|error| {
        let text = format!("{:#}", anyhow::Error::from(error));
        match text.contains("401") {
            true => anyhow::anyhow!("{host} does not accept the token. Sign in again."),
            false => anyhow::anyhow!("{host} did not answer as expected: {text}"),
        }
    })
}

pub fn check(address: &str, token: &str) -> Result<()> {
    connect(address, token).map(drop)
}

/// Group and name as one part of an address.
fn escaped(path: &str) -> String {
    path.replace('%', "%25").replace('/', "%2F")
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// `me` is the number of the person who is signed in.
fn remarks(discussions: &[Value], url: &str, me: Option<u64>) -> Vec<Remark> {
    let author = |note: &Value| match note["author"]["username"].as_str() {
        Some(name) => name.to_owned(),
        None => "someone".into(),
    };
    let mut lines = Vec::new();
    let mut others = Vec::new();
    for discussion in discussions {
        let notes = discussion["notes"].as_array().into_iter().flatten();
        // What GitLab itself writes down, such as new commits.
        let notes: Vec<&Value> = notes.filter(|n| n["system"] != true).collect();
        let Some(first) = notes.first() else { continue };
        let all = notes.iter().map(|note| Note {
            id: note["id"].to_string(),
            author: author(note),
            text: readable(&text(&note["body"])),
            hidden: hidden(&text(&note["body"])),
            own: me.is_some() && note["author"]["id"].as_u64() == me,
        });
        let all: Vec<Note> = all.collect();
        let said = in_one(&all);
        if said.is_empty() {
            continue;
        }
        let position = &first["position"];
        let old = position["new_line"].is_null() && !position["old_line"].is_null();
        let (path, line) = match old {
            true => ("old_path", "old_line"),
            false => ("new_path", "new_line"),
        };
        let place = position[path].as_str();
        let place = place.map(|path| (path.to_owned(), position[line].as_u64()));
        let resolvable = first["resolvable"] == true;
        let resolved = |n: &&Value| n["resolvable"] != true || n["resolved"] == true;
        let remark = Remark {
            author: author(first),
            text: said,
            notes: all,
            old,
            url: format!("{url}#note_{}", first["id"]),
            resolved: resolvable && notes.iter().all(resolved),
            // A plain comment becomes a discussion when somebody answers it.
            thread: discussion["id"].as_str().map(|id| Thread {
                id: id.into(),
                resolvable,
            }),
            place,
        };
        match remark.place {
            Some(_) => lines.push(remark),
            None => others.push(remark),
        }
    }
    lines.extend(others);
    lines
}

fn job(value: &Value) -> Check {
    Check {
        name: match value["stage"].as_str().or(value["pipeline"].as_str()) {
            Some(stage) => format!("{stage} / {}", text(&value["name"])),
            None => text(&value["name"]),
        },
        outcome: match value["status"].as_str().unwrap_or_default() {
            "success" => Outcome::Passed,
            "skipped" | "manual" | "canceled" => Outcome::Skipped,
            "failed" if value["allow_failure"] == true => Outcome::Skipped,
            "failed" => Outcome::Failed,
            _ => Outcome::Pending,
        },
        url: text(&value["web_url"]),
    }
}

impl<'a> GitLab<'a> {
    pub fn new(dir: &'a Path, site: &Site, token: &str) -> Result<Self> {
        Ok(Self {
            dir,
            site: site.clone(),
            client: connect(&site.address, token)?,
        })
    }

    fn ask(
        &self,
        method: Method,
        path: &str,
        query: Vec<(&'static str, String)>,
        body: Vec<(&'static str, String)>,
    ) -> Result<Vec<u8>> {
        let project = escaped(&self.site.path);
        let path = match path {
            "" => format!("projects/{project}"),
            path => format!("projects/{project}/{path}"),
        };
        let ask = Ask {
            method,
            path,
            query,
            body,
        };
        raw(ask).query(&self.client).map_err(|error| {
            let text = error.to_string();
            anyhow::anyhow!("{}: {text}", self.site.host)
        })
    }

    fn get(&self, path: &str, query: Vec<(&'static str, String)>) -> Result<Value> {
        let answer = self.ask(Method::GET, path, query, vec![])?;
        serde_json::from_slice(&answer).context("An answer could not be read")
    }

    /// Before something is said about lines, which are those of the commit that was read.
    fn unchanged(&self, number: u64, commit: &str) -> Result<Value> {
        let value = self.one(number)?;
        ensure!(value["sha"] == commit, "{MOVED}");
        Ok(value)
    }

    fn send(&self, method: Method, path: &str, body: Vec<(&'static str, String)>) -> Result<()> {
        self.ask(method, path, vec![], body).map(drop)
    }

    fn list(&self, path: &str) -> Result<Vec<Value>> {
        let mut all = Vec::new();
        for page in 1..=20 {
            let query = vec![("per_page", "100".into()), ("page", page.to_string())];
            let next = self.get(path, query)?;
            let next = next.as_array().cloned().unwrap_or_default();
            let last = next.len() < 100;
            all.extend(next);
            if last {
                break;
            }
        }
        Ok(all)
    }

    fn read(&self, value: &Value) -> Result<Pull> {
        let number = value["iid"].as_u64().context("no merge request")?;
        let url = text(&value["web_url"]);
        let mut checks: Vec<Check> = match value["head_pipeline"]["id"].as_u64() {
            Some(id) => self.list(&format!("pipelines/{id}/jobs"))?.iter().map(job).collect(),
            None => vec![],
        };
        checks.sort_by(|a, b| (a.outcome, &a.name).cmp(&(b.outcome, &b.name)));
        let (discussions, unread) = match self.list(&format!("merge_requests/{number}/discussions")) {
            Ok(all) => (all, None),
            Err(error) => (vec![], Some(format!("{error:#}"))),
        };
        let me = Ask {
            method: Method::GET,
            path: "user".into(),
            query: vec![],
            body: vec![],
        };
        let me = raw(me).query(&self.client).ok();
        let me = me.and_then(|me| serde_json::from_slice::<Value>(&me).ok()?["id"].as_u64());
        // Not every plan has approvals.
        let approvals = self.get(&format!("merge_requests/{number}/approvals"), vec![]);
        let approvals = approvals.unwrap_or_default();
        let by = approvals["approved_by"].as_array().map_or(0, Vec::len);
        let left = approvals["approvals_left"].as_u64().unwrap_or(0);
        let state = match value["state"].as_str().unwrap_or_default() {
            "merged" => State::Merged,
            "closed" => State::Closed,
            _ if value["draft"] == true => State::Draft,
            _ => State::Open,
        };
        Ok(Pull {
            number,
            title: text(&value["title"]),
            body: readable(&text(&value["description"])),
            state,
            base: text(&value["target_branch"]),
            head: text(&value["source_branch"]),
            commit: text(&value["sha"]),
            unpushed: 0,
            unread,
            review: match (by, left) {
                (_, 1..) => "Review required",
                (1.., _) => "Approved",
                _ if value["detailed_merge_status"] == "requested_changes" => "Changes requested",
                _ => "",
            }
            .into(),
            conflicts: value["has_conflicts"] == true,
            checks,
            remarks: remarks(&discussions, &url, me),
            url,
            service: Kind::GitLab,
        })
    }

    fn one(&self, number: u64) -> Result<Value> {
        self.get(&format!("merge_requests/{number}"), vec![])
    }

    fn edit(&self, number: u64, field: &'static str, value: String) -> Result<()> {
        let path = format!("merge_requests/{number}");
        self.send(Method::PUT, &path, vec![(field, value)])
    }
}

impl Service for GitLab<'_> {
    fn find(&self, branch: &str) -> Result<Option<Pull>> {
        let query = |state: &str| {
            vec![
                ("source_branch", branch.to_owned()),
                ("state", state.to_owned()),
                ("order_by", "updated_at".to_owned()),
                ("per_page", "50".to_owned()),
            ]
        };
        let number = super::fetched(self.dir, branch, "merge-request-");
        if let Some(value) = number.and_then(|number| self.one(number).ok()) {
            return self.read(&value).map(Some);
        }
        // Somebody else's copy of the project may have a branch of the same name.
        let ours = |value: &&Value| {
            value["source_project_id"] == value["target_project_id"]
                || value["sha"].as_str().is_some_and(|sha| git::contains(self.dir, branch, sha))
        };
        // An open one wins over those from before.
        for state in ["opened", "all"] {
            let list = self.get("merge_requests", query(state))?;
            let found = list.as_array().into_iter().flatten().find(ours);
            if let Some(number) = found.and_then(|value| value["iid"].as_u64()) {
                return self.read(&self.one(number)?).map(Some);
            }
        }
        Ok(None)
    }

    fn open(&self) -> Result<Vec<Brief>> {
        let query = vec![
            ("state", "opened".to_owned()),
            ("order_by", "updated_at".to_owned()),
            ("per_page", "100".to_owned()),
        ];
        let list = self.get("merge_requests", query)?;
        let brief = |value: &Value| Brief {
            number: value["iid"].as_u64().unwrap_or_default(),
            title: text(&value["title"]),
            author: text(&value["author"]["username"]),
            head: text(&value["source_branch"]),
            url: text(&value["web_url"]),
            draft: value["draft"] == true,
            review: String::new(),
            day: day(&value["updated_at"]),
        };
        Ok(list.as_array().into_iter().flatten().map(brief).collect())
    }

    fn log_of(&self, check: &Check) -> Result<String> {
        let id = super::github::number_after(&check.url, "jobs").context("this check has no log")?;
        let log = self.ask(Method::GET, &format!("jobs/{id}/trace"), vec![], vec![])?;
        let log = String::from_utf8_lossy(&log);
        // Colours, and the lines GitLab folds.
        let codes = regex::Regex::new(r"\x1b\[[0-9;]*[A-Za-z]|section_(start|end):\d+:\S*\r?")?;
        Ok(end_of(&codes.replace_all(&log, "")))
    }

    fn default_branch(&self) -> Option<String> {
        let project = self.get("", vec![]).ok()?;
        Some(project["default_branch"].as_str()?.to_owned())
    }

    fn create(&self, new: &New) -> Result<()> {
        let title = match new.draft {
            true => format!("Draft: {}", new.title),
            false => new.title.clone(),
        };
        let body = vec![
            ("title", title),
            ("description", crate::review::for_gitlab(&new.body, None)),
            ("source_branch", new.branch.clone()),
            ("target_branch", new.base.clone()),
        ];
        self.send(Method::POST, "merge_requests", body)
    }

    fn merge(&self, number: u64, how: &str, commit: &str) -> Result<()> {
        ensure!(
            how != "rebase",
            "GitLab rebases by the settings of the project. Choose another way, or rebase the branch yourself."
        );
        let body = vec![
            ("sha", commit.to_owned()),
            ("squash", (how == "squash").to_string()),
        ];
        self.send(Method::PUT, &format!("merge_requests/{number}/merge"), body)
    }

    fn change(&self, number: u64, what: &str) -> Result<()> {
        match what {
            "ready" => {
                let title = text(&self.one(number)?["title"]);
                let lower = title.to_lowercase();
                let starts = ["draft:", "[draft]", "(draft)"];
                let start = starts.into_iter().find(|start| lower.starts_with(start));
                let start = start.context("The title does not say that it is a draft.")?;
                self.edit(number, "title", title[start.len()..].trim().to_owned())
            }
            "close" => self.edit(number, "state_event", "close".into()),
            "reopen" => self.edit(number, "state_event", "reopen".into()),
            other => bail!("{other} is not known"),
        }
    }

    fn check_out(&self, number: u64) -> Result<()> {
        let value = self.one(number)?;
        let same = value["source_project_id"] == value["target_project_id"];
        match value["source_branch"].as_str().filter(|_| same) {
            Some(branch) => {
                switch_to(self.dir, &self.site, &format!("refs/heads/{branch}"), branch)
            }
            None => {
                let from = format!("refs/merge-requests/{number}/head");
                switch_to(self.dir, &self.site, &from, &format!("merge-request-{number}"))
            }
        }
    }

    fn diff(&self, number: u64) -> Result<String> {
        let path = format!("merge_requests/{number}/raw_diffs");
        let diff = self.ask(Method::GET, &path, vec![], vec![])?;
        Ok(String::from_utf8_lossy(&diff).into_owned())
    }

    fn comment(&self, number: u64, commit: &str, at: Option<&Place>, text: &str) -> Result<()> {
        let mut body = vec![("body", crate::review::for_gitlab(text, at))];
        let Some(at) = at else {
            let path = format!("merge_requests/{number}/notes");
            return self.send(Method::POST, &path, body);
        };
        let versions = self.unchanged(number, commit)?["diff_refs"].clone();
        body.extend(position(&versions, &self.diff(number)?, at));
        let path = format!("merge_requests/{number}/discussions");
        self.send(Method::POST, &path, body)
    }

    fn reply(&self, pull: &Pull, thread: &Thread, text: &str) -> Result<()> {
        let path = format!(
            "merge_requests/{}/discussions/{}/notes",
            pull.number, thread.id
        );
        let text = crate::review::for_gitlab(text, None);
        self.send(Method::POST, &path, vec![("body", text)])
    }

    fn resolve(&self, pull: &Pull, thread: &Thread, on: bool) -> Result<()> {
        let path = format!("merge_requests/{}/discussions/{}", pull.number, thread.id);
        self.send(Method::PUT, &path, vec![("resolved", on.to_string())])
    }

    fn rewrite(&self, pull: &Pull, thread: &Thread, note: &str, text: Option<&str>) -> Result<()> {
        let path = format!(
            "merge_requests/{}/discussions/{}/notes/{note}",
            pull.number, thread.id
        );
        match text {
            Some(text) => {
                let text = crate::review::for_gitlab(text, None);
                self.send(Method::PUT, &path, vec![("body", text)])
            }
            None => self.send(Method::DELETE, &path, vec![]),
        }
    }

    /// First as drafts, which GitLab then shows to everybody at once.
    fn submit(&self, pull: &Pull, review: &Review) -> Result<()> {
        ensure!(
            review.verdict != Verdict::RequestChanges || !review.text.is_empty() || !review.comments.is_empty(),
            "Say what has to change."
        );
        let base = format!("merge_requests/{}", pull.number);
        let drafts = format!("{base}/draft_notes");
        // Those are of the person's web pages and would go along.
        let before = self.list(&drafts)?;
        ensure!(
            before.is_empty(),
            "There are {} drafts of yours on {}. Send or delete them there first.",
            before.len(),
            self.site.host
        );
        let versions = self.unchanged(pull.number, &pull.commit)?["diff_refs"].clone();
        // GitLab may still work on the new commits.
        ensure!(versions["head_sha"] == *pull.commit, "{MOVED}");
        let mut notes = Vec::new();
        if !review.comments.is_empty() {
            let diff = self.diff(pull.number)?;
            for (at, text) in &review.comments {
                let mut body = vec![("note", crate::review::for_gitlab(text, Some(at)))];
                body.extend(position(&versions, &diff, at));
                notes.push(body);
            }
        }
        if !review.text.is_empty() {
            notes.push(vec![("note", crate::review::for_gitlab(&review.text, None))]);
        }
        let mut own = Vec::new();
        let write = || -> Result<()> {
            for body in notes {
                let made = self.ask(Method::POST, &drafts, vec![], body)?;
                own.push(serde_json::from_slice::<Value>(&made)?["id"].clone());
            }
            // Publishing takes all of them along, also those written on the web meanwhile.
            let all = self.list(&drafts)?;
            ensure!(
                all.iter().all(|draft| own.contains(&draft["id"])),
                "Somebody wrote drafts of yours on {} meanwhile. Send or delete them there first.",
                self.site.host
            );
            Ok(())
        };
        if let Err(error) = write() {
            // Nothing half done stays there.
            for id in own {
                let _ = self.send(Method::DELETE, &format!("{drafts}/{id}"), vec![]);
            }
            return Err(error);
        }
        if !review.comments.is_empty() || !review.text.is_empty() {
            let state = match review.verdict {
                Verdict::RequestChanges => vec![("reviewer_state", "requested_changes".to_owned())],
                _ => vec![],
            };
            self.send(Method::POST, &format!("{drafts}/bulk_publish"), state)?;
            let left = self.list(&drafts)?.len();
            ensure!(left == 0, "{} kept {left} comments as drafts.", self.site.host);
        }
        if review.verdict == Verdict::Approve {
            let sha = vec![("sha", pull.commit.clone())];
            let approved = self.send(Method::POST, &format!("{base}/approve"), sha);
            approved.context("The comments were sent, but not the approval")?;
        }
        Ok(())
    }
}

/// Where a comment goes. Lines that did not change have to be named with both of their numbers.
fn position(versions: &Value, diff: &str, at: &Place) -> Vec<(&'static str, String)> {
    let files = crate::diff::split_files(diff);
    let file = files.into_iter().find(|(path, _)| *path == at.path);
    let file = file.map(|(_, text)| text).unwrap_or_default();
    let from = file.lines().find_map(|l| l.strip_prefix("rename from "));
    let kind = if at.line.is_some() { "text" } else { "file" };
    let mut body = vec![
        ("position[position_type]", kind.to_owned()),
        ("position[base_sha]", text(&versions["base_sha"])),
        ("position[start_sha]", text(&versions["start_sha"])),
        ("position[head_sha]", text(&versions["head_sha"])),
        ("position[new_path]", at.path.clone()),
        ("position[old_path]", from.unwrap_or(&at.path).to_owned()),
    ];
    let mut line = |old: bool, line: usize, names: [&'static str; 3]| {
        let both = crate::diff::both_lines(&file, old, line);
        body.extend(both.0.map(|n| (names[0], n.to_string())));
        body.extend(both.1.map(|n| (names[1], n.to_string())));
        if let (false, (Some(_), None) | (None, Some(_))) = (names[2].is_empty(), both) {
            body.push((names[2], if old { "old" } else { "new" }.into()));
        }
    };
    if let Some(end) = at.line {
        line(at.old, end, ["position[old_line]", "position[new_line]", ""]);
        if let Some((old, start)) = at.start {
            let names = [
                "position[line_range][start][old_line]",
                "position[line_range][start][new_line]",
                "position[line_range][start][type]",
            ];
            line(old, start, names);
            let names = [
                "position[line_range][end][old_line]",
                "position[line_range][end][new_line]",
                "position[line_range][end][type]",
            ];
            line(at.old, end, names);
        }
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn discussions_are_read() {
        let note = |body: &str, more: Value| {
            let mut note = json!({ "id": 5, "body": body, "author": { "username": "ann", "id": 7 },
                "system": false, "resolvable": false });
            for (key, value) in more.as_object().unwrap() {
                note[key] = value.clone();
            }
            note
        };
        let on = |old: Value, new: Value, resolved: bool| {
            json!({ "resolvable": true, "resolved": resolved, "position":
                { "old_path": "a.py", "new_path": "b.py", "old_line": old, "new_line": new } })
        };
        let all = remarks(
            &[
                json!({ "id": "x1", "notes": [note("Hello", json!({}))] }),
                json!({ "id": "x2", "notes": [note("added 1 commit", json!({ "system": true }))] }),
                json!({ "id": "x3", "notes": [
                    note("Why?", on(json!(4), Value::Null, true)),
                    note("So", on(json!(4), Value::Null, true)) ] }),
                json!({ "id": "x4", "notes": [note("Same line", on(json!(4), json!(6), false))] }),
            ],
            "u",
            Some(7),
        );
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].notes.len(), 2);
        assert!(all[0].notes[1].own && all[0].notes[1].id == "5" && all[0].notes[1].text == "So");
        assert_eq!(all[0].text, "Why?\n\n**ann:** So");
        assert_eq!(all[0].place, Some(("a.py".into(), Some(4))));
        assert!(all[0].old && all[0].resolved && !all[1].resolved && !all[1].old);
        assert_eq!(all[1].place, Some(("b.py".into(), Some(6))));
        assert!(all[2].place.is_none() && !all[2].resolved);
        assert_eq!(all[2].url, "u#note_5");
    }
}
