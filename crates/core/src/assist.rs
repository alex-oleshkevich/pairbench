//! Short jobs beside the sessions: a read-only agent answers one question. Commit
//! messages, commands, codemaps and wiki pages all go through here.

use crate::event::{Answer, Body, Channel, Command, Event, Mode, Prompt, TurnEnd};
use crate::provider::SessionSpec;
use crate::runtime::Handle;
use crate::store::Team;
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::ops::Range;
use std::time::Duration;

/// How long an agent may say nothing at all before a job is given up.
const SILENCE: Duration = Duration::from_secs(180);

/// The session a short job runs in: read-only and without history.
pub fn spec(mut spec: SessionSpec, model: Option<String>) -> SessionSpec {
    spec.mode = Mode::Ask;
    spec.resume = None;
    spec.fork = false;
    spec.team = Team::Single;
    spec.tuning = Default::default();
    spec.browser = None;
    spec.android = None;
    spec.computer = None;
    spec.bridge = None;
    spec.short = true;
    let id = uuid::Uuid::new_v4();
    let folder = std::env::temp_dir().join(format!("debil-{id}"));
    spec.context_file = folder.join("context.json");
    if let Some(model) = model.filter(|m| !m.is_empty()) {
        spec.model = Some(model);
    }
    spec
}

/// Drives a started session to the text of its answer. Dropping the future stops the agent.
pub async fn answer(handle: Handle, prompt: impl Into<Prompt>) -> Result<String> {
    answer_within(handle, prompt.into(), SILENCE).await
}

async fn answer_within(mut handle: Handle, prompt: Prompt, silence: Duration) -> Result<String> {
    let _ = handle.commands.send(Command::Prompt(prompt));
    let mut blocks: Vec<(String, String)> = Vec::new();
    loop {
        let next = tokio::time::timeout(silence, handle.events.recv()).await;
        let Ok(next) = next else {
            bail!("The agent said nothing for {} seconds.", silence.as_secs());
        };
        let Some(event) = next else { break };
        match event {
            Event::Delta {
                id,
                channel: Channel::Assistant,
                text,
            } => match blocks.iter_mut().find(|b| b.0 == id) {
                Some(block) => block.1.push_str(&text),
                None => blocks.push((id, text)),
            },
            Event::Item(item) if item.parent.is_none() => {
                if let Body::Assistant { text } = item.body {
                    match blocks.iter_mut().find(|b| b.0 == item.id) {
                        Some(block) => block.1 = text,
                        None => blocks.push((item.id, text)),
                    }
                }
            }
            Event::Request(request) => {
                let answer = Answer::Deny {
                    feedback: Some("Nobody can answer here, and this job is read-only.".into()),
                };
                let _ = handle.commands.send(Command::Answer {
                    request: request.id,
                    answer,
                });
            }
            Event::TurnEnded { end } => {
                let _ = handle.commands.send(Command::Shutdown);
                return match end {
                    TurnEnd::Completed => Ok(blocks.pop().map(|b| b.1).unwrap_or_default()),
                    TurnEnd::Interrupted => bail!("It was stopped."),
                    TurnEnd::Failed(error) => bail!("{error}"),
                };
            }
            Event::Stopped { error: Some(error) } => bail!("{error}"),
            Event::Stopped { error: None } => break,
            _ => {}
        }
    }
    bail!("It was stopped.")
}

/// The first JSON object in a text that fits and has something in it.
pub fn find_json<T: DeserializeOwned>(text: &str, full: impl Fn(&T) -> bool) -> Result<T> {
    let mut problem = None;
    for (start, _) in text.match_indices('{') {
        let mut stream = serde_json::Deserializer::from_str(&text[start..]).into_iter::<Value>();
        if let Some(Ok(value)) = stream.next() {
            match serde_json::from_value(value) {
                Ok(value) if full(&value) => return Ok(value),
                Ok(_) => {}
                Err(error) => problem = problem.or(Some(error)),
            }
        }
    }
    match problem {
        Some(error) => Err(error).context("The model answered in an unexpected form"),
        None => bail!("The model did not answer in the asked-for form."),
    }
}

/// Models like to wrap a single line in a code block.
pub fn unfence(text: &str) -> String {
    let text = text.trim();
    let one_line = text.strip_prefix("```").and_then(|t| t.strip_suffix("```"));
    if let Some(inner) = one_line.filter(|t| !t.contains('\n')) {
        return inner.trim().into();
    }
    let Some((body, _)) = block(text) else {
        let inner = text.strip_prefix('`').and_then(|t| t.strip_suffix('`'));
        // Only one pair around it all; "see `a` and `b`" keeps its own.
        return inner.filter(|t| !t.contains('`')).unwrap_or(text).into();
    };
    body.trim_end().to_owned()
}

/// What the code block at the start of an answer holds, and whether something follows it.
fn block(answer: &str) -> Option<(&str, bool)> {
    let text = answer.trim();
    let ticks = |line: &str| line.len() - line.trim_start_matches('`').len();
    let fence = ticks(text);
    if fence < 3 {
        return None;
    }
    let (info, body) = text[fence..].split_once('\n').unwrap_or(("", ""));
    let closes =
        |line: &str| ticks(line) >= fence && line.trim_matches(['`', ' ', '\t']).is_empty();
    // Markdown has blocks of its own, and those without a language look like an end.
    let last = body.rfind('\n').map_or(0, |at| at + 1);
    if matches!(info.trim(), "md" | "markdown" | "mdx") && closes(&body[last..]) {
        return Some((&body[..last], false));
    }
    let (mut at, mut depth) = (0, 1);
    for line in body.split_inclusive('\n') {
        if closes(line.trim_end()) {
            depth -= 1;
        } else if ticks(line) >= 3 && !line.trim_start_matches('`').contains('`') {
            depth += 1;
        }
        if depth == 0 {
            return Some((&body[..at], at + line.len() < body.len()));
        }
        at += line.len();
    }
    // The answer was cut, or the end stands behind the last line.
    Some((body.trim_end_matches('`'), false))
}

/// Code for the file `path` out of an answer. Unlike [`unfence`] it keeps the space in front of
/// the first line.
pub fn code(path: &str, answer: &str) -> String {
    let ending = path.rsplit_once('.').map(|(_, ending)| ending);
    // What a block in a text is followed by belongs to the text, not to the model's explanation.
    let prose = matches!(ending, Some("md" | "markdown" | "mdx" | "txt" | "rst"));
    let body = match block(answer) {
        Some((body, more)) if !(more && prose) => body,
        _ => answer,
    };
    body.trim_end().to_owned()
}

/// New code in place of `old`: models often leave out the indentation around it.
pub fn in_place_of(path: &str, old: &str, answer: &str) -> String {
    let code = code(path, answer);
    let code = code.trim_start_matches(['\n', '\r']);
    let indent = |line: &str| line.len() - line.trim_start().len();
    let first = old.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let lead = &first[..indent(first)];
    let least = |text: &str| {
        let lines = text.lines().filter(|l| !l.trim().is_empty());
        lines.map(indent).min().unwrap_or(0)
    };
    let (top, rest) = code.split_once('\n').unwrap_or((code, ""));
    let opens = top.trim_end().ends_with([':', '{', '(', '[']);
    let mut new = if lead.is_empty() || code.starts_with([' ', '\t']) || old.trim().is_empty() {
        code.to_owned()
    } else if least(rest) >= lead.len() + usize::from(opens) {
        // Only the first line lost it.
        format!("{lead}{code}")
    } else {
        let lines = code.lines().map(|l| match l.trim() {
            "" => String::new(),
            _ => format!("{lead}{l}"),
        });
        lines.collect::<Vec<_>>().join("\n")
    };
    if old.ends_with('\n') {
        new.push('\n');
    }
    new
}

fn shorten(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

pub fn commit_message(diff: &str, recent: &str) -> String {
    format!(
        "Write a git commit message for this change: a subject of at most 72 characters in the imperative, \
         and if the change needs explaining, a blank line and a short body. Match the style of the recent \
         subjects. Answer with the message only, without quotes or a code block.\n\n\
         Recent subjects:\n{recent}\n\nChange:\n{}",
        shorten(diff, 60_000)
    )
}

/// Title on the first line, then the description.
pub fn pull_request(commits: &str, diff: &str) -> String {
    format!(
        "Write the title and the description of a pull request for this branch. The first line is the \
         title, at most 72 characters, in the imperative. Then a blank line, then a short description in \
         Markdown: what changes for the people who use or maintain this, and why. No headings, no list of \
         files, nothing you cannot see here. Answer with the text only.\n\nCommits:\n{commits}\n\nChange:\n{}",
        shorten(diff, 60_000)
    )
}

/// The command itself from an answer that should hold one, whatever is around it.
pub fn one_line(answer: &str) -> String {
    let text = unfence(answer);
    let line = text.lines().map(str::trim).find(|l| !l.is_empty());
    let line = line.unwrap_or_default();
    unfence(line.strip_prefix("$ ").unwrap_or(line))
}

pub fn shell_command(wish: &str, os: &str) -> String {
    format!(
        "Write one shell command for {os} that does this: {wish}\n\
         Answer with the command only, on one line, without a code block. Do not run anything."
    )
}

/// Quick review, sent into the session itself.
pub fn quick_review(diff: &str) -> String {
    let size = diff.chars().count();
    let cut = match size > 100_000 {
        true => "\n[The rest is left out. Read the files for it.]",
        false => "",
    };
    let diff = shorten(diff, 100_000);
    format!(
        "Review the changes below, made in this workspace since the session began. Look for bugs, security holes, \
         lost data, missing error handling and broken edge cases first, then for slow code and code that does \
         not fit the style around it. Read the files you need, but do not change anything. Answer with one or two \
         sentences on the whole. If there is something to fix, add a code block marked `findings` after it, worst \
         first, with one JSON object on each line and nothing else:\n\
         {{\"place\": \"path/to/file:line\", \"level\": \"high, medium or low\", \"title\": \"what goes wrong, and when\", \
         \"fix\": \"how to fix it\"}}\n\nThe changes:\n{diff}{cut}"
    )
}

/// What a quick review found.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Finding {
    pub place: String,
    pub level: String,
    pub title: String,
    #[serde(default)]
    pub fix: String,
}

/// Reads the block of a quick review. The last line may be cut off while it is being written,
/// anything else that is no finding gives nothing, so that the text is shown as it is.
pub fn findings(text: &str, complete: bool) -> Option<Vec<Finding>> {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let mut list = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        match serde_json::from_str(line) {
            Ok(finding) => list.push(finding),
            Err(_) if !complete && n + 1 == lines.len() => {}
            Err(_) => return None,
        }
    }
    (!list.is_empty()).then_some(list)
}

/// Rewrites a command that waits for approval.
pub fn change_command(command: &str, wish: &str) -> String {
    format!(
        "Change this shell command as asked. Answer with the new command only, without a code block. \
         Do not run anything.\n\nCommand:\n{command}\n\nChange: {wish}"
    )
}

/// Inline Command in the editor: new text for the selection, or new code at the cursor.
pub fn rewrite(path: &str, before: &str, selected: &str, after: &str, wish: &str) -> String {
    let tail: String = before
        .chars()
        .rev()
        .take(6000)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let task = if selected.is_empty() {
        "Write the code to insert at <cursor/>.".to_owned()
    } else {
        "Rewrite the part inside <selected>.".to_owned()
    };
    let middle = if selected.is_empty() {
        "<cursor/>".to_owned()
    } else {
        format!("<selected>{selected}</selected>")
    };
    format!(
        "{task} Instruction: {wish}\nAnswer with the new code only, with its indentation, without the tags, \
         a code block or an explanation. Do not change any file.\n\nFile {path}:\n{tail}{middle}{}",
        shorten(after, 3000)
    )
}

/// What to do with code that was copied from somewhere else, for [`rewrite`].
pub fn fit(copied: &str) -> String {
    format!(
        "Put the code below here. Write it in the language of this file, and fit names, style and indentation \
         to it. Change nothing else about what it does, and leave out what is already there, like imports.\n\n{}",
        shorten(copied, 20_000)
    )
}

/// What a name or a piece of code means. `at` is where it stands in the file.
pub fn explain(place: &str, piece: &str, text: &str, at: usize) -> String {
    let from = text[..at]
        .char_indices()
        .rev()
        .nth(3000)
        .map_or(0, |(at, _)| at);
    format!(
        "Explain this piece of code at {place} to someone who reads it for the first time:\n{}\n\n\
         Say what it is for, what it does and what is easy to miss, and where else in this codebase it matters. \
         Look it up instead of guessing. Answer in Markdown with at most 200 words and without a heading. \
         Do not change anything.\n\nThe file around it:\n{}",
        shorten(piece, 12_000),
        shorten(&text[from..], 9000)
    )
}

/// What follows the cursor, for Tab.
pub fn completion(path: &str, before: &str, after: &str, context: &str) -> String {
    let tail: Vec<char> = before.chars().rev().take(3000).collect();
    let tail: String = tail.into_iter().rev().collect();
    format!(
        "You complete code. Answer only with the text to insert at <cursor/>, at most a few lines, no \
         explanation and no code block. Answer with nothing if nothing fits.\n\n{context}File {path}:\n{tail}<cursor/>{}",
        shorten(after, 1000)
    )
}

/// What else Tab may go by. Empty parts are left out.
pub fn tab_context(chat: &str, copied: &str, terminal: &str) -> String {
    let mut text = String::new();
    if !chat.trim().is_empty() {
        text += &format!(
            "The end of the person's conversation with a coding agent in this project, which tells what \
             they are at:\n{}\n\n",
            chat.trim()
        );
    }
    if !copied.trim().is_empty() {
        let copied = shorten(copied.trim(), 2000);
        text += &format!(
            "What the person copied last, which may have nothing to do with it:\n{copied}\n\n"
        );
    }
    if !terminal.trim().is_empty() {
        let count = terminal.chars().count();
        let end: String = terminal.chars().skip(count.saturating_sub(1500)).collect();
        text += &format!("The end of what the terminal shows:\n{}\n\n", end.trim());
    }
    text
}

/// The last things that were said in a conversation, the newest last. Long ones are cut.
pub fn chat_end(said: impl DoubleEndedIterator<Item = (bool, String)>) -> String {
    let mut parts = Vec::new();
    let mut left = 3000;
    for (person, text) in said.rev().filter(|(_, text)| !text.trim().is_empty()).take(6) {
        let who = if person { "Person" } else { "Agent" };
        let part = format!("{who}: {}", shorten(text.trim(), 1000));
        let size = part.chars().count();
        if size > left {
            break;
        }
        left -= size;
        parts.push(part);
    }
    parts.reverse();
    parts.join("\n")
}

/// The next change somewhere else in the file, for Tab.
pub fn next_edit(path: &str, edits: &str, text: &str, cursor: usize, context: &str) -> String {
    let (before, after) = text.split_at(cursor);
    let tail: Vec<char> = before.chars().rev().take(12_000).collect();
    let tail: String = tail.into_iter().rev().collect();
    format!(
        "You predict the next edit. The user is changing a file, and the change may make another one \
         necessary elsewhere in the same file, such as a renamed name or a new argument that is still \
         missing in a call. Answer with one JSON object and nothing else: {{\"old\": text to replace, \
         copied exactly with its whole lines, \"new\": what takes its place}}. Pick a place away from \
         <cursor/>. Answer {{}} if nothing has to follow, which is the usual case.\n\n\
         {context}What the user changed so far:\n{}\n\nFile {path}:\n{tail}<cursor/>{}",
        shorten(edits, 4000),
        shorten(after, 12_000)
    )
}

/// Where a predicted edit goes. `None` if there is none, if its place is not clear, or if it is
/// where the cursor is, since that is what completion is for.
pub fn found_edit(answer: &str, text: &str, cursor: usize) -> Option<(Range<usize>, String)> {
    #[derive(Deserialize)]
    struct Edit {
        old: String,
        new: String,
    }
    let edit: Edit = serde_json::from_str(code("", answer).trim()).ok()?;
    if edit.old.trim().is_empty() || edit.old == edit.new {
        return None;
    }
    let mut places = text.match_indices(&edit.old).map(|(at, _)| at);
    let (start, more) = (places.next()?, places.next());
    let range = start..start + edit.old.len();
    if more.is_some() || (range.start <= cursor && cursor <= range.end) {
        return None;
    }
    Some((range, edit.new))
}

/// How a part of the code works, step by step, with places to jump to.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Codemap {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub created: u64,
    pub groups: Vec<Group>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Group {
    pub title: String,
    pub summary: String,
    pub nodes: Vec<Node>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Node {
    pub title: String,
    pub file: String,
    pub line: u64,
    pub detail: String,
    /// Titles of nodes this one calls or leads to.
    pub leads_to: Vec<String>,
}

pub fn codemap(topic: &str) -> String {
    format!(
        "Make a map of this codebase that explains: {topic}\n\
         Explore the code first. Follow the order in which things run. Every place must exist: check file and line.\n\
         Answer with one JSON object in a ```json block and nothing else: {{\"title\": short, \"summary\": 2 or 3 sentences, \
         \"groups\": [{{\"title\": stage, \"summary\": one sentence, \"nodes\": [{{\"title\": what happens, \"file\": relative path, \
         \"line\": number, \"detail\": one sentence, \"leads_to\": [titles of nodes that follow]}}]}}]}}. \
         Use 2 to 6 groups with 2 to 6 nodes each."
    )
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Topics {
    pub topics: Vec<String>,
}

/// What somebody may want a codemap of, going by what they worked on.
pub fn topics(files: &[String], commits: &str) -> String {
    let files: Vec<&str> = files.iter().take(30).map(String::as_str).collect();
    format!(
        "Suggest 3 or 4 topics for a map of this codebase that explains how a part of it works. Go by what the \
         person worked on lately. Look at a few of the files, but be quick. Each topic is a short question or \
         feature of at most 10 words, such as \"How a message gets from the form to the database\". Answer with \
         one JSON object and nothing else: {{\"topics\": [text]}}.\n\nFiles they opened or changed:\n{}\n\n\
         Latest commits:\n{commits}",
        files.join("\n")
    )
}

impl Codemap {
    /// As context for a conversation.
    pub fn to_markdown(&self) -> String {
        let mut text = format!("# {}\n\n{}\n", self.title, self.summary);
        for group in &self.groups {
            text.push_str(&format!("\n## {}\n\n{}\n\n", group.title, group.summary));
            for node in &group.nodes {
                text.push_str(&format!(
                    "- {} (`{}:{}`): {}\n",
                    node.title, node.file, node.line, node.detail
                ));
            }
        }
        text
    }
}

/// An overview of a project in pages.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wiki {
    pub created: u64,
    /// The commit it describes.
    pub commit: String,
    pub pages: Vec<Page>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Page {
    pub title: String,
    pub content: String,
}

pub fn wiki() -> String {
    "Write a short wiki for this codebase for someone new to it. Explore the code first and only state what you saw.\n\
     Answer with one JSON object in a ```json block and nothing else: {\"pages\": [{\"title\": short, \"content\": Markdown}]}. \
     Write 3 to 8 pages: an overview, how to build and run it, the architecture, then one page per important part. \
     Leave out what .devinignore, .windsurfignore or .codeiumignore list, if there are any. Name files as `path:line`. Use a ```mermaid diagram where it helps."
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_only_hears_what_there_is() {
        assert_eq!(tab_context("", " ", ""), "");
        assert!(tab_context("You: rename it\n", "", "").contains("You: rename it"));
        let text = tab_context("", "fn copied()", &"x".repeat(5000));
        assert!(text.contains("fn copied()") && text.len() < 2000);
        let prompt = completion("a.rs", "let a = ", ";", &text);
        assert!(prompt.contains("fn copied()") && prompt.contains("let a = <cursor/>;"));
    }

    #[test]
    fn the_next_edit_has_one_clear_place_away_from_the_cursor() {
        let text = "fn a(x) {}\na()\nb()\n";
        let find = |answer: &str, cursor| found_edit(answer, text, cursor);
        let answer = "```json\n{\"old\": \"a()\", \"new\": \"a(1)\"}\n```";
        assert_eq!(find(answer, 5), Some((11..14, "a(1)".into())));
        assert_eq!(find(answer, 12), None, "the cursor is there");
        assert_eq!(find(r#"{"old":"()","new":"(1)"}"#, 0), None, "two places");
        assert_eq!(find(r#"{"old":"c()","new":"c(1)"}"#, 0), None);
        assert_eq!(find("{}", 0), None);
        assert_eq!(find("Nothing to do.", 0), None);
    }

    #[test]
    fn code_blocks_inside_an_answer_stay() {
        let page = "# Build\n```sh\ncargo build\n```\nDone";
        for fence in ["```markdown", "```md", "````", "```"] {
            let end = fence.trim_end_matches(char::is_alphabetic);
            let answer = format!("{fence}\n{page}\n{end}\n");
            assert_eq!(code("a.md", &answer), page, "{fence}");
        }
        assert_eq!(code("a.md", page), page);
        let bare = "A\n```\nx\n```\nB";
        assert_eq!(code("a.md", &format!("```markdown\n{bare}\n```")), bare);
        // A page may begin with a block, but code is not followed by prose.
        let begins = "```sh\nls\n```\nThis lists files.";
        assert_eq!(code("a.md", begins), begins);
        assert_eq!(code("a.sh", begins), "ls");
        assert_eq!(code("a.rs", "```rust\nlet a = 1;"), "let a = 1;", "cut");
        assert_eq!(
            code("a.rs", "```rust\n/// ```\n/// x\n/// ```\nfn a() {}\n```"),
            "/// ```\n/// x\n/// ```\nfn a() {}"
        );
    }

    #[tokio::test]
    async fn an_agent_that_says_nothing_is_given_up() {
        let (commands, mut asked) = tokio::sync::mpsc::unbounded_channel();
        let (say, events) = tokio::sync::mpsc::unbounded_channel();
        let handle = Handle { commands, events };
        let _ = say.send(Event::Delta {
            id: "a".into(),
            channel: Channel::Assistant,
            text: "well".into(),
        });
        let error = answer_within(handle, "x".to_owned().into(), Duration::from_millis(20)).await;
        assert!(error.unwrap_err().to_string().contains("said nothing"));
        assert!(matches!(asked.recv().await, Some(Command::Prompt(_))));
        assert!(asked.recv().await.is_none(), "the agent is let go");
    }

    #[test]
    fn findings_are_read_while_they_are_written() {
        let one = r#"{"place":"a.rs:3","level":"high","title":"Panics on an empty list","fix":"Check it"}"#;
        let two = r#"{"place":"b.rs","level":"low","title":"Slow"}"#;
        let text = format!("{one}\n\n{two}\n");
        let list = findings(&text, true).unwrap();
        assert_eq!(
            (list.len(), list[0].place.as_str(), list[1].fix.as_str()),
            (2, "a.rs:3", "")
        );
        let cut = &text[..text.len() - 6];
        assert_eq!(findings(cut, false).unwrap().len(), 1);
        assert_eq!(
            findings(cut, true),
            None,
            "nothing is left out without a word"
        );
        assert_eq!(findings("", false), None);
    }

    #[test]
    fn a_command_is_one_line() {
        assert_eq!(one_line("```sh\nls -la\n```"), "ls -la");
        assert_eq!(one_line("`git status`"), "git status");
        assert_eq!(one_line("$ du -sh *\n"), "du -sh *");
        assert_eq!(one_line("echo `date`"), "echo `date`");
        assert_eq!(one_line(" \n"), "");
    }

    #[test]
    fn answers_are_taken_out_of_their_wrapping() {
        assert_eq!(unfence("```sh\nls -la\n```"), "ls -la");
        assert_eq!(unfence("`ls`"), "ls");
        assert_eq!(unfence("```ls -la```"), "ls -la");
        assert_eq!(unfence("  git status \n"), "git status");
        assert_eq!(code("a.py", "\n    x()\n"), "\n    x()");
        assert_eq!(code("a.py", "```py\n    x()\n```"), "    x()");
        let old = "    a()\n    b()\n";
        assert_eq!(in_place_of("a.py", old, "    c()"), "    c()\n");
        assert_eq!(
            in_place_of("a.py", old, "if c:\n    d()"),
            "    if c:\n        d()\n"
        );
        assert_eq!(
            in_place_of("a.py", old, "c()\n    d()"),
            "    c()\n    d()\n"
        );
        assert_eq!(in_place_of("a.py", "", "\n  c()\n"), "  c()");
        let text = "I looked at {this} and {}.\n```json\n{\"title\":\"T\",\"groups\":[{\"title\":\"G\",\"nodes\":[{\"title\":\"N\",\"file\":\"a.rs\",\"line\":3}]}]}\n```";
        let full = |map: &Codemap| !map.groups.is_empty();
        let map = find_json(text, full).unwrap();
        assert_eq!(map.groups[0].nodes[0].line, 3);
        assert!(map.to_markdown().contains("- N (`a.rs:3`)"));
        assert!(find_json("no", full).is_err());
        assert!(find_json("{\"title\":\"T\"}", full).is_err());
    }
}
