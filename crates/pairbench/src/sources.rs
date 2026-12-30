use crate::look::run;
use crate::vault::{Fetch, Part, Target};
use crate::worker::Desk;
use anyhow::{Context as _, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use debil_core::pull::finish;
use debil_core::store::{read_json, write_json};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use tokio::runtime::Handle;

const LINEAR: &str = "LINEAR_API_KEY";
const LIST: &str = "number,title,labels,assignees,updatedAt,author,url,state";
const MAX_DOC: u64 = 2_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Issues {
    #[default]
    Github,
    Linear,
    None,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sources {
    pub issues: Issues,
    /// The key of the team in Linear.
    pub team: String,
    pub docs: Option<PathBuf>,
}

impl Default for Sources {
    fn default() -> Self {
        Self {
            issues: Issues::Github,
            team: String::new(),
            docs: Some("".into()),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum About {
    Sources(Option<Sources>),
    Issues,
    Issue(String),
    Comment { issue: String, text: String },
    Close(String),
    Docs,
    Doc(PathBuf),
}

fn gh(dir: &Path, args: &[&str]) -> Result<String> {
    let mut command = Command::new("gh");
    let command = command.current_dir(dir).args(args).stdin(Stdio::null());
    let done = finish(command.env("GH_PROMPT_DISABLED", "1"));
    let done = done.map_err(|error| match error.is::<std::io::Error>() {
        true => error.context("`gh` is not installed on this worker"),
        false => error,
    })?;
    let error = String::from_utf8_lossy(&done.stderr);
    ensure!(
        !error.contains("no git remotes found"),
        "This folder has no remote repository. Add one with `git remote add`."
    );
    ensure!(done.status.success(), "{}", error.trim());
    Ok(String::from_utf8_lossy(&done.stdout).into_owned())
}

fn github_issues(dir: &Path) -> Result<Vec<Value>> {
    let args = [
        "issue", "list", "--state", "open", "--limit", "100", "--json", LIST,
    ];
    Ok(serde_json::from_str(&gh(dir, &args)?)?)
}

fn number(id: &str) -> Result<&str> {
    ensure!(
        !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()),
        "This is not an issue."
    );
    Ok(id)
}

fn texts(list: &Value, key: &str) -> Vec<String> {
    let list = list.as_array().into_iter().flatten();
    list.filter_map(|one| one[key].as_str().map(str::to_owned))
        .collect()
}

fn from_github(issue: &Value) -> Value {
    let comments = issue["comments"].as_array().into_iter().flatten();
    let comments = comments.map(
        |c| json!({ "author": c["author"]["login"], "text": c["body"], "time": c["createdAt"] }),
    );
    json!({
        "id": issue["number"].to_string(), "name": format!("#{}", issue["number"]),
        "title": issue["title"], "url": issue["url"], "updated": issue["updatedAt"],
        "author": issue["author"]["login"], "labels": texts(&issue["labels"], "name"),
        "assignees": texts(&issue["assignees"], "login"), "state": issue["state"],
        "text": issue["body"], "comments": comments.collect::<Vec<_>>(),
    })
}

fn from_linear(issue: &Value) -> Value {
    let comments = issue["comments"]["nodes"].as_array().into_iter().flatten();
    let comments = comments
        .map(|c| json!({ "author": c["user"]["name"], "text": c["body"], "time": c["createdAt"] }));
    let assignee = issue["assignee"]["name"].as_str();
    json!({
        "id": issue["id"], "name": issue["identifier"], "title": issue["title"],
        "url": issue["url"], "updated": issue["updatedAt"], "author": issue["creator"]["name"],
        "labels": texts(&issue["labels"]["nodes"], "name"),
        "assignees": assignee.into_iter().collect::<Vec<_>>(), "state": issue["state"]["name"],
        "text": issue["description"], "comments": comments.collect::<Vec<_>>(),
    })
}

const SHORT: &str = "id identifier title url updatedAt creator { name } assignee { name } \
                     labels { nodes { name } } state { name }";

impl Desk {
    fn sources(&self) -> BTreeMap<PathBuf, Sources> {
        read_json(&self.data().join("sources.json")).unwrap_or_default()
    }

    fn linear(self: &Arc<Self>, project: &Path, query: &str, variables: Value) -> Result<Value> {
        let body = json!({ "query": query, "variables": variables }).to_string();
        let what = Fetch {
            session: String::new(),
            project: Some(project.into()),
            target: Target::Secret(LINEAR.into()),
            method: "POST".into(),
            path: "api.linear.app/graphql".into(),
            headers: vec![("content-type".into(), "application/json".into())],
            body: STANDARD.encode(body),
        };
        let mut parts = self.fetch(what).context("The host is not connected.")?;
        let mut data = Vec::new();
        while let Some(part) = Handle::current().block_on(parts.next()) {
            match part {
                Part::Data(piece) => data.extend(STANDARD.decode(piece)?),
                Part::End(Some(error)) => bail!("{error}"),
                Part::End(None) => break,
                Part::Head { .. } => {}
            }
        }
        let answer: Value = serde_json::from_slice(&data).context("Linear did not answer")?;
        if let Some(error) = answer["errors"][0]["message"].as_str() {
            bail!("Linear: {error}");
        }
        Ok(answer["data"].clone())
    }

    pub fn about(self: &Arc<Self>, project: &Path, what: About) -> Result<Value> {
        let all = self.sources();
        let own = all.get(project).cloned().unwrap_or_default();
        let linear = own.issues == Issues::Linear;
        match what {
            About::Sources(new) => {
                if let Some(new) = &new {
                    let mut all = all;
                    all.insert(project.into(), new.clone());
                    write_json(&self.data().join("sources.json"), &all)?;
                }
                Ok(json!(new.unwrap_or(own)))
            }
            About::Issues if linear => {
                let query = format!(
                    "query($team: String!) {{ issues(first: 100, orderBy: updatedAt, filter: {{ \
                     team: {{ key: {{ eq: $team }} }}, state: {{ type: {{ nin: [\"completed\", \"canceled\"] }} }} \
                     }}) {{ nodes {{ {SHORT} }} }} }}"
                );
                let found = self.linear(project, &query, json!({ "team": own.team }))?;
                let found = found["issues"]["nodes"].as_array().into_iter().flatten();
                Ok(found.map(from_linear).collect())
            }
            About::Issues if own.issues == Issues::None => Ok(json!([])),
            About::Issues => Ok(github_issues(project)?.iter().map(from_github).collect()),
            About::Issue(id) if linear => {
                let query = format!(
                    "query($id: String!) {{ issue(id: $id) {{ {SHORT} description \
                     comments {{ nodes {{ body createdAt user {{ name }} }} }} }} }}"
                );
                let found = self.linear(project, &query, json!({ "id": id }))?;
                Ok(from_linear(&found["issue"]))
            }
            About::Issue(id) => {
                let list = format!("{LIST},body,comments");
                let args = ["issue", "view", number(&id)?, "--json", &list];
                let found: Value = serde_json::from_str(&gh(project, &args)?)?;
                Ok(from_github(&found))
            }
            About::Comment { issue, text } if linear => {
                let query = "mutation($id: String!, $text: String!) { commentCreate(input: { issueId: $id, body: $text }) { success } }";
                self.linear(project, query, json!({ "id": issue, "text": text }))?;
                Ok(Value::Null)
            }
            About::Comment { issue, text } => {
                gh(
                    project,
                    &["issue", "comment", number(&issue)?, "--body", &text],
                )?;
                Ok(Value::Null)
            }
            About::Close(id) if linear => {
                let query = "query($team: String!) { workflowStates(filter: { team: { key: { eq: $team } }, type: { eq: \"completed\" } }) { nodes { id } } }";
                let states = self.linear(project, query, json!({ "team": own.team }))?;
                let state = &states["workflowStates"]["nodes"][0]["id"];
                ensure!(state.is_string(), "The team has no state for done issues.");
                let query = "mutation($id: String!, $state: String!) { issueUpdate(id: $id, input: { stateId: $state }) { success } }";
                self.linear(project, query, json!({ "id": id, "state": state }))?;
                Ok(Value::Null)
            }
            About::Close(id) => {
                gh(project, &["issue", "close", number(&id)?])?;
                Ok(Value::Null)
            }
            About::Docs => {
                let Some(docs) = own.docs else {
                    return Ok(json!([]));
                };
                let list = run(
                    project,
                    &[
                        "ls-files",
                        "-z",
                        "--cached",
                        "--others",
                        "--exclude-standard",
                        "--",
                        "*.md",
                    ],
                )?;
                let own = |name: &&str| !name.is_empty() && Path::new(name).starts_with(&docs);
                let mut names: Vec<&str> = list.split('\0').filter(own).collect();
                names.sort_unstable();
                names.dedup();
                Ok(json!(names))
            }
            About::Doc(path) => {
                let root = project.canonicalize()?;
                let path = root.join(path).canonicalize()?;
                ensure!(path.starts_with(&root), "This file is not in the project.");
                ensure!(path.metadata()?.len() < MAX_DOC, "This file is too large.");
                Ok(json!(std::fs::read_to_string(path)?))
            }
        }
    }
}
