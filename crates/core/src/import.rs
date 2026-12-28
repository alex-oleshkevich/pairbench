//! What can be taken over from editors that keep their settings like VS Code.

use crate::config::{self, Appearance};
use anyhow::{Context as _, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};

const EDITORS: [(&str, &str); 5] = [
    ("Cursor", "Cursor"),
    ("VS Code", "Code"),
    ("VS Code Insiders", "Code - Insiders"),
    ("VSCodium", "VSCodium"),
    ("Windsurf", "Windsurf"),
];

#[derive(Debug, Default, PartialEq)]
pub struct Found {
    /// In the order the editor tries them.
    pub code_fonts: Vec<String>,
    pub code_font_size: Option<f32>,
    pub appearance: Option<Appearance>,
    /// Command and key, such as `workbench.action.quickOpen` and `ctrl-p`.
    pub keys: Vec<(String, String)>,
}

/// Editors with settings on this computer, with the folder of those.
pub fn editors() -> Vec<(&'static str, PathBuf)> {
    let base = if cfg!(target_os = "macos") {
        config::home().join("Library/Application Support")
    } else {
        let set = std::env::var_os("XDG_CONFIG_HOME").filter(|dir| !dir.is_empty());
        set.map_or_else(|| config::home().join(".config"), PathBuf::from)
    };
    let folder = |(name, dir): (&'static str, &str)| (name, base.join(dir).join("User"));
    let there = |(_, dir): &(&str, PathBuf)| {
        dir.join("settings.json").is_file() || dir.join("keybindings.json").is_file()
    };
    EDITORS.into_iter().map(folder).filter(there).collect()
}

pub fn read(dir: &Path) -> Result<Found> {
    let load = |name: &str| -> Result<Value> {
        let path = dir.join(name);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Value::Null),
            Err(error) => return Err(error).context(path.display().to_string()),
        };
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        json5::from_str(&text).with_context(|| path.display().to_string())
    };
    Ok(found(&load("settings.json")?, &load("keybindings.json")?))
}

fn found(settings: &Value, keys: &Value) -> Found {
    let fonts = settings["editor.fontFamily"].as_str().unwrap_or_default();
    let fonts = fonts
        .split(',')
        .map(|font| font.trim().trim_matches(['\'', '"']));
    let size = settings["editor.fontSize"].as_f64();
    let theme = settings["workbench.colorTheme"]
        .as_str()
        .unwrap_or_default();
    let theme = theme.to_lowercase();
    let appearance = if settings["window.autoDetectColorScheme"] == true {
        Some(Appearance::System)
    } else if theme.contains("light") {
        Some(Appearance::Light)
    } else if theme.contains("dark") {
        Some(Appearance::Dark)
    } else {
        None
    };
    let keys = keys.as_array().into_iter().flatten().filter_map(|entry| {
        let (command, key) = (entry["command"].as_str()?, entry["key"].as_str()?);
        // Two keys after each other, and keys that work only in some places, have no match here.
        let simple = !key.trim().contains(' ') && entry.get("when").is_none();
        (simple && !command.starts_with('-')).then(|| (command.to_owned(), key_name(key)))
    });
    Found {
        code_fonts: fonts.filter(|f| !f.is_empty()).map(String::from).collect(),
        code_font_size: size
            .filter(|size| (6. ..=40.).contains(size))
            .map(|s| s as f32),
        appearance,
        keys: keys.collect(),
    }
}

/// `ctrl+shift+f` as it is written here: `ctrl-shift-f`.
fn key_name(key: &str) -> String {
    let key = key.trim().to_lowercase();
    // The plus key itself.
    match key.strip_suffix("++") {
        Some(modifiers) => format!("{}-+", modifiers.replace('+', "-")),
        None => key.replace('+', "-"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_with_comments_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let settings = r#"{
            // mine
            "editor.fontFamily": "'Fira Code', \"Hack\", monospace",
            "editor.fontSize": 13,
            "workbench.colorTheme": "Default Dark Modern", /* night */
        }"#;
        let keys = r#"[
            { "key": "ctrl+shift+g", "command": "workbench.action.quickOpen" },
            { "key": "ctrl+k ctrl+x", "command": "workbench.action.openSettings" },
            { "key": "ctrl+m", "command": "a", "when": "editorTextFocus" },
            { "key": "ctrl+p", "command": "-workbench.action.quickOpen" },
        ]"#;
        std::fs::write(dir.path().join("settings.json"), settings).unwrap();
        std::fs::write(dir.path().join("keybindings.json"), keys).unwrap();
        let found = read(dir.path()).unwrap();
        assert_eq!(found.code_fonts, ["Fira Code", "Hack", "monospace"]);
        assert_eq!(found.code_font_size, Some(13.));
        assert_eq!(found.appearance, Some(Appearance::Dark));
        let quick = ("workbench.action.quickOpen".into(), "ctrl-shift-g".into());
        assert_eq!(found.keys, [quick]);
        assert_eq!(key_name("ctrl++"), "ctrl-+");

        std::fs::write(dir.path().join("settings.json"), "{ broken").unwrap();
        let error = format!("{:#}", read(dir.path()).unwrap_err());
        assert!(error.contains("settings.json"), "{error}");
        assert_eq!(read(Path::new("/nowhere")).unwrap(), Found::default());
    }
}
