//! Typing on a device. One without a keyboard takes letters only from adb.

use super::{Input, Live, wire};
use anyhow::{Context as _, Result};

/// Our name of a key, the number Android has for it, and the name on the web.
const KEYS: [(&str, u16, &str); 20] = [
    ("back", 4, "GoBack"),
    ("home", 3, "GoHome"),
    ("recents", 187, "AppSwitch"),
    ("power", 26, "Power"),
    ("volume_up", 24, "AudioVolumeUp"),
    ("volume_down", 25, "AudioVolumeDown"),
    ("enter", 66, "Enter"),
    ("backspace", 67, "Backspace"),
    ("delete", 112, "Delete"),
    ("tab", 61, "Tab"),
    ("escape", 111, "Escape"),
    ("up", 19, "ArrowUp"),
    ("down", 20, "ArrowDown"),
    ("left", 21, "ArrowLeft"),
    ("right", 22, "ArrowRight"),
    ("line_start", 122, "Home"),
    ("line_end", 123, "End"),
    ("page_up", 92, "PageUp"),
    ("page_down", 93, "PageDown"),
    ("paste", 279, ""),
];
/// Every device takes the first of them from the emulator.
const ALWAYS: usize = 6;

pub(super) fn names() -> Vec<&'static str> {
    KEYS.iter().map(|(name, ..)| *name).collect()
}

pub(super) fn known(name: &str) -> Result<&'static str> {
    let found = KEYS.iter().find(|(known, ..)| *known == name);
    let found = found
        .with_context(|| format!("there is no key {name}. There are {}", names().join(", ")))?;
    Ok(found.0)
}

/// Longer text goes over the clipboard: keys would take long, and some could get lost.
const LONG: usize = 500;

fn is_plain(text: &str) -> bool {
    // `input text` reads %s as a space.
    text.len() <= LONG
        && text
            .bytes()
            .all(|b| (b' '..=b'~').contains(&b) && b != b'%')
}

pub(super) async fn enter(live: &Live, client: &wire::Client, inputs: Vec<Input>) -> Result<()> {
    let mut script: Vec<String> = vec![];
    let mut inputs = inputs.into_iter().peekable();
    while let Some(input) = inputs.next() {
        match input {
            Input::Text(mut text) => {
                while let Some(Input::Text(more)) = inputs.next_if(|i| matches!(i, Input::Text(_)))
                {
                    text.push_str(&more);
                }
                if is_plain(&text) && live.avd.keyboard {
                    run(live, &mut script).await?;
                    client.text(&text).await?;
                } else if is_plain(&text) {
                    script.push(format!("input text {}", shlex::try_quote(&text)?));
                } else {
                    run(live, &mut script).await?;
                    client.set_clipboard(&text).await?;
                    // The emulator hands it over in its own time.
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                    script.push("input keyevent 279".into());
                    run(live, &mut script).await?;
                }
            }
            Input::Key(name) => {
                let at = KEYS
                    .iter()
                    .position(|(known, ..)| *known == name)
                    .context("unknown key")?;
                let (_, number, web) = KEYS[at];
                if !web.is_empty() && (at < ALWAYS || live.avd.keyboard) {
                    run(live, &mut script).await?;
                    client.key(web).await?;
                } else {
                    script.push(format!("input keyevent {number}"));
                }
            }
            Input::Touch { .. } => {}
        }
    }
    run(live, &mut script).await
}

async fn run(live: &Live, script: &mut Vec<String>) -> Result<()> {
    if script.is_empty() {
        return Ok(());
    }
    let script = std::mem::take(script).join("; ");
    live.adb()?.shell(&script, 60).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_simple_text_is_typed_letter_by_letter() {
        assert!(is_plain("it's $5; rm -rf"));
        assert!(!is_plain("50%s") && !is_plain("žuvis") && !is_plain("a\nb"));
        assert!(!is_plain(&"a".repeat(LONG + 1)));
        assert!(known("back").is_ok() && known("BACK; reboot").is_err());
    }
}
