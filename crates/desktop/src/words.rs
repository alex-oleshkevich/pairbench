use std::collections::HashMap;
use std::fmt::Display;
use std::sync::LazyLock;

const ENGLISH: [&str; 4] = [
    include_str!("../../../web/src/en/a.json"),
    include_str!("../../../web/src/en/b.json"),
    include_str!("../../../web/src/en/c.json"),
    include_str!("en.json"),
];

static WORDS: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
    let read = |text| serde_json::from_str::<HashMap<String, String>>(text).expect("our own file");
    ENGLISH.into_iter().flat_map(read).collect()
});

/// Read once, so that a new choice counts from the next start.
static IS_ENGLISH: LazyLock<bool> = LazyLock::new(|| {
    let chosen = crate::setting("language").as_str().map(str::to_owned);
    let system = || {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
    };
    !cfg!(test) && !chosen.or_else(system).unwrap_or_default().starts_with("ru")
});

pub fn is_english() -> bool {
    *IS_ENGLISH
}

fn english(text: &'static str) -> &'static str {
    WORDS.get(text).map_or(text, String::as_str)
}

pub fn t(text: &'static str) -> &'static str {
    if is_english() { english(text) } else { text }
}

fn put(text: &str, values: &[&dyn Display]) -> String {
    let mut all = text.to_owned();
    for (at, value) in values.iter().enumerate() {
        all = all.replace(&format!("{{{at}}}"), &value.to_string());
    }
    all
}

/// The text with `{0}`, `{1}` in it replaced by the values.
pub fn fill(text: &'static str, values: &[&dyn Display]) -> String {
    put(t(text), values)
}

/// 1 файл, 2 файла, 5 файлов. The English words are under `файл|файла|файлов` as `file|files`.
pub fn many(count: usize, one: &str, few: &str, more: &str) -> String {
    if is_english() {
        let words = WORDS.get(&format!("{one}|{few}|{more}"));
        let (single, plural) = words
            .and_then(|words| words.split_once('|'))
            .unwrap_or((one, more));
        return format!("{count} {}", if count == 1 { single } else { plural });
    }
    format!("{count} {}", form(count, [one, few, more]))
}

/// Which of the three Russian forms goes with `count`.
pub fn form<T>(count: usize, [one, few, more]: [T; 3]) -> T {
    match (count % 10, count % 100) {
        (1, hundred) if hundred != 11 => one,
        (2..=4, hundred) if !(12..=14).contains(&hundred) => few,
        _ => more,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sources() -> Vec<(String, String)> {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
        let list = |dir: &str| {
            std::fs::read_dir(dir)
                .unwrap()
                .flatten()
                .collect::<Vec<_>>()
        };
        let files = list(dir)
            .into_iter()
            .chain(list(&format!("{dir}/settings")));
        let files = files.filter(|file| file.path().extension().is_some_and(|e| e == "rs"));
        let read = |file: std::fs::DirEntry| {
            let text = std::fs::read_to_string(file.path()).unwrap();
            let own = text.split("#[cfg(test)]").next().unwrap().to_owned();
            (file.file_name().into_string().unwrap(), own)
        };
        let all = files.map(read);
        all.filter(|(name, _)| name != "words.rs").collect()
    }

    fn is_russian(text: &str) -> bool {
        text.chars().any(|c| matches!(c, 'А'..='я' | 'Ё' | 'ё'))
    }

    fn strings(text: &str) -> Vec<(String, String)> {
        let mut found = Vec::new();
        let mut from = 0;
        while let Some(at) = text[from..].find('"').map(|at| from + at) {
            if text[..at].ends_with('\'') && text[at + 1..].starts_with('\'') {
                from = at + 1;
                continue;
            }
            let mut end = at + 1;
            while let Some(c) = text[end..].chars().next().filter(|c| *c != '"') {
                end += if c == '\\' { 2 } else { c.len_utf8() };
            }
            let before = text[..at].trim_end().to_owned();
            let own = serde_json::from_str(&text[at..=end]).unwrap_or_default();
            found.push((before, own));
            from = end + 1;
        }
        found
    }

    #[::core::prelude::v1::test]
    fn every_russian_text_has_english_words() {
        let mut missing = Vec::new();
        for (name, text) in sources() {
            for (before, own) in strings(&text) {
                if !is_russian(&own) {
                    continue;
                }
                let is_many = before
                    .rsplit("many(")
                    .next()
                    .is_some_and(|rest| rest.len() < 200)
                    && before.contains("many(")
                    && !before.ends_with("t(")
                    && !before.ends_with("fill(");
                let known = WORDS.contains_key(&own);
                let translated = before.ends_with("t(") || before.ends_with("fill(");
                if !(translated && known || is_many) {
                    missing.push(format!("{name}: {own}"));
                }
            }
        }
        assert!(missing.is_empty(), "{}", missing.join("\n"));
    }
}
