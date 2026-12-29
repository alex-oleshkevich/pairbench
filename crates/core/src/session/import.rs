use super::*;
use crate::provider::{claude::content_text, tool_from_input};
use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const HEAD: usize = 60;
const LISTED: usize = 200;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Talk {
    pub agent: String,
    pub id: String,
    pub title: String,
    pub cwd: PathBuf,
    pub updated: u64,
    pub file: PathBuf,
}

fn files(dir: &Path, deep: usize, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "jsonl") {
            found.push(path);
        } else if deep > 0 && path.is_dir() {
            files(&path, deep - 1, found);
        }
    }
}

fn lines(file: &Path) -> Result<impl Iterator<Item = Value>> {
    let file = std::fs::File::open(file).with_context(|| file.display().to_string())?;
    let lines = BufReader::new(file).lines().map_while(std::io::Result::ok);
    Ok(lines.filter_map(|line| serde_json::from_str(&line).ok()))
}

// What a program puts in front of the first message is not what the person said.
fn said(content: &Value) -> Option<String> {
    let text = match content {
        Value::Array(parts) => {
            let texts = parts.iter().filter_map(|part| part["text"].as_str());
            texts.filter(|text| is_own(text)).collect::<Vec<_>>().join("\n")
        }
        _ => content_text(content),
    };
    is_own(&text).then(|| text.trim().to_owned())
}

fn is_own(text: &str) -> bool {
    let text = text.trim_start();
    !text.is_empty() && !text.starts_with('<') && !text.starts_with("# AGENTS.md")
}

fn talk(agent: &str, file: PathBuf, wanted: &str) -> Option<Talk> {
    let updated = file.metadata().ok()?.modified().ok()?;
    let (mut id, mut cwd, mut title) = (None, None, None);
    let opened = BufReader::new(std::fs::File::open(&file).ok()?);
    for text in opened.lines().map_while(std::io::Result::ok).take(HEAD) {
        // Most of thousands of files are about other folders, and their first lines are long.
        if text.contains("\"cwd\":") && !text.contains(wanted) {
            return None;
        }
        let Ok(line) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if agent == "codex" {
            let load = &line["payload"];
            if line["type"] == "session_meta" {
                if load["source"].is_object() {
                    return None;
                }
                id = load["id"].as_str().map(str::to_owned);
                cwd = load["cwd"].as_str().map(PathBuf::from);
            } else if load["type"] == "message" && load["role"] == "user" {
                title = said(&load["content"]);
            }
        } else {
            id = id.or_else(|| line["sessionId"].as_str().map(str::to_owned));
            cwd = cwd.or_else(|| line["cwd"].as_str().map(PathBuf::from));
            if line["type"] == "user" && line["isMeta"] != true && line["isSidechain"] != true {
                title = said(&line["message"]["content"]);
            }
        }
        if title.is_some() && cwd.is_some() {
            break;
        }
    }
    Some(Talk {
        agent: agent.into(),
        id: id?,
        title: first_line(&title?, 80),
        cwd: cwd?,
        updated: updated.duration_since(UNIX_EPOCH).ok()?.as_secs(),
        file,
    })
}

/// Talks that Claude Code and Codex keep of the work in this folder, the newest first.
pub fn talks(home: &Path, dir: &Path) -> Vec<Talk> {
    let places = [("claude", ".claude/projects", 1), ("codex", ".codex/sessions", 3)];
    let mut found = Vec::new();
    let wanted = json!(dir).to_string();
    let wanted = wanted.trim_matches('"');
    for (agent, place, deep) in places {
        let mut all = Vec::new();
        files(&home.join(place), deep, &mut all);
        all.sort_by_cached_key(|file| std::cmp::Reverse(file.metadata().and_then(|m| m.modified()).ok()));
        let all = all.into_iter().filter_map(|file| talk(agent, file, wanted));
        found.extend(all.filter(|talk| talk.cwd.starts_with(dir)).take(LISTED));
    }
    found.sort_by_key(|talk| std::cmp::Reverse(talk.updated));
    found.truncate(LISTED);
    found
}

fn claude(file: &Path, cwd: &Path) -> Result<Vec<Item>> {
    let mut items: Vec<Item> = Vec::new();
    for line in lines(file)? {
        let skipped = ["isSidechain", "isMeta", "isCompactSummary"];
        if skipped.iter().any(|key| line[*key] == true) {
            continue;
        }
        let content = &line["message"]["content"];
        let id = line["uuid"].as_str().unwrap_or_default();
        match line["type"].as_str() {
            Some("user") => {
                for block in content.as_array().into_iter().flatten() {
                    finish(&mut items, &block["tool_use_id"], &block["content"], &block["is_error"]);
                }
                if let Some(text) = said(content) {
                    items.push(Item::new(id, None, Body::User(Prompt { text, ..Prompt::default() })));
                }
            }
            Some("assistant") => {
                for (at, block) in content.as_array().into_iter().flatten().enumerate() {
                    let body = match block["type"].as_str() {
                        Some("text") => Body::Assistant { text: content_text(&json!([block])) },
                        Some("tool_use") => {
                            let name = block["name"].as_str().unwrap_or("tool");
                            Body::Tool(tool_from_input(name, &block["input"], cwd))
                        }
                        _ => continue,
                    };
                    let own = block["id"].as_str().map(str::to_owned);
                    items.push(Item::new(own.unwrap_or(format!("{id}:{at}")), None, body));
                }
            }
            _ => {}
        }
    }
    Ok(items)
}

fn codex(file: &Path, cwd: &Path) -> Result<Vec<Item>> {
    let mut items: Vec<Item> = Vec::new();
    for (at, line) in lines(file)?.enumerate() {
        let load = &line["payload"];
        if line["type"] != "response_item" {
            continue;
        }
        let id = format!("codex-{at}");
        match load["type"].as_str().unwrap_or_default() {
            "message" if load["role"] == "user" => {
                if let Some(text) = said(&load["content"]) {
                    items.push(Item::new(id, None, Body::User(Prompt { text, ..Prompt::default() })));
                }
            }
            "message" if load["role"] == "assistant" => {
                let text = content_text(&load["content"]);
                items.push(Item::new(id, None, Body::Assistant { text }));
            }
            "function_call" | "custom_tool_call" => {
                let input = load["arguments"].as_str().or(load["input"].as_str()).unwrap_or_default();
                let args: Value = serde_json::from_str(input).unwrap_or(json!({ "input": input }));
                let command = match &args["cmd"] {
                    Value::Null => &args["command"],
                    cmd => cmd,
                };
                let command = match command {
                    Value::Array(words) => {
                        words.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")
                    }
                    other => other.as_str().unwrap_or_default().to_owned(),
                };
                let name = load["name"].as_str().unwrap_or("tool");
                let mut tool = match command.is_empty() {
                    true => tool_from_input(name, &args, cwd),
                    false => tool_from_input("Bash", &json!({ "command": command }), cwd),
                };
                if tool.title.is_empty() {
                    tool.title = first_line(input, 200);
                }
                let call = load["call_id"].as_str().unwrap_or(&id);
                items.push(Item::new(call, None, Body::Tool(tool)));
            }
            "function_call_output" | "custom_tool_call_output" => {
                finish(&mut items, &load["call_id"], &load["output"], &Value::Null);
            }
            _ => {}
        }
    }
    Ok(items)
}

fn finish(items: &mut [Item], id: &Value, output: &Value, failed: &Value) {
    let Some(id) = id.as_str() else { return };
    let item = items.iter_mut().rev().find(|item| item.id == id);
    if let Some(Body::Tool(tool)) = item.map(|item| &mut item.body) {
        tool.output = content_text(output);
        tool.status = match failed == true {
            true => ToolStatus::Failed,
            false => ToolStatus::Done,
        };
    }
}

pub fn import(id: String, home: &Path, file: &Path, store: &Store) -> Result<Session> {
    let file = file.canonicalize()?;
    let under = |place: &str| home.join(place).canonicalize().is_ok_and(|dir| file.starts_with(dir));
    let agent = match (under(".claude/projects"), under(".codex/sessions")) {
        (true, _) => "claude",
        (_, true) => "codex",
        _ => bail!("{} is not a talk of Claude Code or Codex.", file.display()),
    };
    let talk = talk(agent, file, "").context("There is no conversation in it.")?;
    if !talk.cwd.is_dir() {
        bail!("Its folder {} is gone.", talk.cwd.display());
    }
    let items = match agent {
        "claude" => claude(&talk.file, &talk.cwd)?,
        _ => codex(&talk.file, &talk.cwd)?,
    };
    let meta = SessionMeta {
        id,
        title: talk.title,
        agent: talk.agent,
        cwd: talk.cwd,
        provider_session: Some(talk.id),
        // The program that has it may still use it.
        fork: true,
        ..SessionMeta::default()
    };
    Ok(Session::from_items(meta, items, store))
}

impl Session {
    pub(crate) fn from_items(meta: SessionMeta, items: Vec<Item>, store: &Store) -> Self {
        let mut session = Self::new(meta);
        for item in items {
            session.push(Event::Item(item));
        }
        session.close_open_tools(ToolStatus::Stopped);
        session.flush(store);
        session
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(file: &Path, lines: &[Value]) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let lines: Vec<String> = lines.iter().map(Value::to_string).collect();
        std::fs::write(file, lines.join("\n")).unwrap();
    }

    #[test]
    fn talks_of_other_programs_come_in() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let store = Store::open(home.path().join("data")).unwrap();
        let one = home.path().join(".claude/projects/-work/c1.jsonl");
        write(&one, &[
            json!({"type": "user", "isMeta": true, "sessionId": "c1", "cwd": dir, "message": {"content": "note"}}),
            json!({"type": "user", "uuid": "u1", "message": {"content": "Mend the door"}}),
            json!({"type": "assistant", "uuid": "a1", "message": {"content": [
                {"type": "text", "text": "Yes"},
                {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "ls"}}]}}),
            json!({"type": "user", "uuid": "u2", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "t1", "content": "door"}]}}),
        ]);
        let two = home.path().join(".codex/sessions/2026/12/28/r.jsonl");
        let user = |text: &str| json!({"type": "response_item", "payload":
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": text}]}});
        write(&two, &[
            json!({"type": "session_meta", "payload": {"id": "x1", "cwd": dir, "source": "exec"}}),
            user("<environment_context>"),
            user("Paint it"),
            json!({"type": "response_item", "payload": {"type": "function_call", "call_id": "k",
                "name": "shell", "arguments": "{\"command\":[\"ls\",\"-l\"]}"}}),
            json!({"type": "response_item", "payload": {"type": "function_call_output", "call_id": "k", "output": "ok"}}),
        ]);
        let mut found = talks(home.path(), &dir);
        found.sort_by(|a, b| a.agent.cmp(&b.agent));
        let told: Vec<_> = found.iter().map(|t| (t.id.as_str(), t.title.as_str())).collect();
        assert_eq!(told, [("c1", "Mend the door"), ("x1", "Paint it")]);
        assert_eq!(talks(home.path(), Path::new("/elsewhere")), []);

        for (file, title) in [(&one, "ls"), (&two, "ls -l")] {
            let session = import("new".into(), home.path(), file, &store).unwrap();
            assert!(session.meta.fork && session.meta.provider_session.is_some());
            let tool = session.items.iter().find_map(|i| match &i.body {
                Body::Tool(tool) => Some(tool),
                _ => None,
            });
            let tool = tool.unwrap();
            assert!(tool.title == title && tool.status == ToolStatus::Done && !tool.output.is_empty());
        }
        assert!(import("no".into(), home.path(), &home.path().join("data"), &store).is_err());
    }
}
