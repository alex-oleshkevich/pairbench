//! Unified diffs in the `git diff` layout, which the UI's diff view parses.

use std::ops::Range;
use std::path::Path;

/// `old: None` means the file is new, `new: None` that it was deleted.
pub fn file_diff(path: &str, old: Option<&str>, new: Option<&str>) -> String {
    let (before, after) = (old.unwrap_or(""), new.unwrap_or(""));
    if old.is_some() == new.is_some() && before == after {
        return String::new();
    }
    let path = path.trim_start_matches('/');
    let mut out = format!("diff --git a/{path} b/{path}\n");
    if old.is_none() {
        out.push_str("new file mode 100644\n");
    }
    if new.is_none() {
        out.push_str("deleted file mode 100644\n");
    }
    let from = if old.is_some() {
        format!("a/{path}")
    } else {
        "/dev/null".into()
    };
    let to = if new.is_some() {
        format!("b/{path}")
    } else {
        "/dev/null".into()
    };
    let diff = similar::TextDiff::from_lines(before, after);
    out.push_str(
        &diff
            .unified_diff()
            .context_radius(3)
            .header(&from, &to)
            .to_string(),
    );
    out
}

/// Added and removed line counts of a unified diff.
pub fn stats(diff: &str) -> (usize, usize) {
    let (mut added, mut removed) = (0, 0);
    let mut in_hunk = false;
    for line in diff.lines() {
        if line.starts_with("diff --git") {
            in_hunk = false;
        } else if line.starts_with("@@") {
            in_hunk = true;
        } else if in_hunk && line.starts_with('+') {
            added += 1;
        } else if in_hunk && line.starts_with('-') {
            removed += 1;
        }
    }
    (added, removed)
}

/// One `(path, diff)` per file of a multi-file diff.
pub fn split_files(diff: &str) -> Vec<(String, String)> {
    let mut files: Vec<(String, String)> = Vec::new();
    for line in diff.split_inclusive('\n') {
        if let Some(names) = line.strip_prefix("diff --git ") {
            let path = names
                .trim_end()
                .rsplit_once(" b/")
                .map(|(_, p)| p)
                .unwrap_or(names.trim_end());
            files.push((path.trim_end_matches('"').to_owned(), String::new()));
        }
        if let Some(file) = files.last_mut() {
            file.1.push_str(line);
        }
    }
    files
}

/// One changed place of a file, as an editor shows it. Rows are counted from 0.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// The new lines, or where the ones that are gone have been.
    pub rows: Range<usize>,
    pub gone: Vec<String>,
    /// `None` if it cannot be taken or put back on its own.
    pub part: Option<Part>,
}

/// Where the diff of one file changed something.
pub fn places(diff: &str) -> Vec<Place> {
    let mut places: Vec<Place> = Vec::new();
    let mut row = 0;
    let (mut inside, mut open) = (false, false);
    for line in diff.lines() {
        if let Some((_, range)) = line.split_once(" +").filter(|_| line.starts_with("@@")) {
            let range = range.split(' ').next().unwrap_or_default();
            let (start, count) = range.split_once(',').unwrap_or((range, "1"));
            // An empty side is numbered by the line before it.
            row = start.parse().unwrap_or(1) - usize::from(count != "0");
            (inside, open) = (true, false);
            continue;
        }
        let sign = line.chars().next().unwrap_or(' ');
        match sign {
            _ if !inside => continue,
            '\\' => continue,
            '+' | '-' => {}
            _ => {
                (row, open) = (row + 1, false);
                continue;
            }
        }
        if !open {
            open = true;
            places.push(Place {
                rows: row..row,
                gone: vec![],
                part: None,
            });
        }
        let place = places.last_mut().expect("one is open");
        if sign == '+' {
            row += 1;
            place.rows.end = row;
        } else {
            place.gone.push(line[1..].trim_end_matches('\r').to_owned());
        }
    }
    let parts = parts(diff);
    if parts.len() == places.len() {
        for (place, part) in places.iter_mut().zip(parts) {
            place.part = Some(part);
        }
    }
    places
}

/// One run of added and removed lines, which can be taken or put back on its own.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Part {
    /// First line of the run: its number, and whether it is one that was removed.
    pub line: usize,
    pub removed: bool,
    /// Taken back with `git apply -R` in a file that has all the other changes.
    pub undo: String,
    /// Applied to a file that has none of the other changes. `None` for a renamed file.
    pub take: Option<String>,
}

/// Lines of one file's diff with a text in them, and whether each is one that was removed.
pub fn lines_with(diff: &str, what: &str) -> Vec<(bool, usize)> {
    let (mut old, mut new) = (0, 0);
    let mut found = Vec::new();
    let body = diff.lines().skip_while(|line| !line.starts_with("@@"));
    for line in body {
        if line.starts_with("@@") {
            let start = |sign: char| {
                let number = line.split_once(sign).map_or("", |(_, rest)| rest);
                let end = number.find(|c: char| !c.is_ascii_digit());
                number[..end.unwrap_or(number.len())].parse().unwrap_or(1)
            };
            (old, new) = (start('-'), start('+'));
            continue;
        }
        let Some((sign, text)) = line.split_at_checked(1) else {
            continue;
        };
        if sign == "\\" {
            continue;
        }
        let removed = sign == "-";
        if !crate::tools::find_text(text, what).is_empty() {
            found.push((removed, if removed { old } else { new }));
        }
        old += usize::from(sign != "+");
        new += usize::from(!removed);
    }
    found
}

/// The parts of one file's diff, as `split_files` gives it. A file that is new, deleted
/// or not text has none: it can only be taken or put back as a whole.
pub fn parts(diff: &str) -> Vec<Part> {
    // A line keeps the "no newline at the end" note that follows it.
    let mut lines: Vec<String> = Vec::new();
    for line in diff.split_inclusive('\n') {
        match lines.last_mut() {
            Some(last) if line.starts_with('\\') => last.push_str(line),
            _ => lines.push(line.to_owned()),
        }
    }
    let header = lines.iter().take_while(|l| !l.starts_with("@@"));
    let header: Vec<&str> = header.map(String::as_str).collect();
    let find = |start: &str| header.iter().copied().find(|l| l.starts_with(start));
    let (Some(from), Some(to)) = (find("--- "), find("+++ ")) else {
        return Vec::new();
    };
    if find("new file").is_some() || find("deleted file").is_some() {
        return Vec::new();
    }
    let renamed = find("rename from").is_some();
    let same = to.replacen("+++ ", "--- ", 1).replacen("b/", "a/", 1);
    let mut parts = Vec::new();
    let (mut old, mut new) = (0, 0);
    let mut at = header.len();
    while at < lines.len() {
        let line = &lines[at];
        if line.starts_with("@@") {
            let start = |sign: char| -> usize {
                let number = line.split_once(sign).map_or("", |(_, rest)| rest);
                let end = number.find(|c: char| !c.is_ascii_digit());
                number[..end.unwrap_or(number.len())].parse().unwrap_or(1)
            };
            // An empty side is numbered by the line before it.
            let empty = |sign: char| {
                let range = line.split_once(sign).map_or("", |(_, rest)| rest);
                range.split(' ').next().unwrap_or("").ends_with(",0")
            };
            old = start('-') + usize::from(empty('-'));
            new = start('+') + usize::from(empty('+'));
            at += 1;
            continue;
        }
        let changed = |l: &String| l.starts_with(['+', '-']);
        if !changed(line) {
            (old, new, at) = (old + 1, new + 1, at + 1);
            continue;
        }
        let end = at + lines[at..].iter().take_while(|l| changed(l)).count();
        let run = &lines[at..end];
        // Lines around the run as they are on one side of the diff.
        let patch = |side: char, from: &str| {
            let skip = if side == '+' { '-' } else { '+' };
            let around = |l: &&String| !l.starts_with(skip);
            let as_context = |l: &String| format!(" {}", &l[1..]);
            let hunk = |l: &&String| !l.starts_with("@@");
            let mut before: Vec<String> = lines[header.len()..at]
                .iter()
                .rev()
                .take_while(hunk)
                .filter(around)
                .take(3)
                .map(as_context)
                .collect();
            before.reverse();
            let after: Vec<String> = lines[end..]
                .iter()
                .take_while(hunk)
                .filter(around)
                .take(3)
                .map(as_context)
                .collect();
            let context = before.len() + after.len();
            let count = |sign: char| run.iter().filter(|l| l.starts_with(sign)).count() + context;
            let first = if side == '+' { new } else { old } - before.len();
            let range = |sign: char| {
                let count = count(sign);
                format!("{},{count}", first - usize::from(count == 0))
            };
            format!(
                "{from}{to}@@ -{} +{} @@\n{}{}{}",
                range('-'),
                range('+'),
                before.concat(),
                run.concat(),
                after.concat()
            )
        };
        let removed = line.starts_with('-');
        parts.push(Part {
            line: if removed { old } else { new },
            removed,
            undo: patch('+', &same),
            take: (!renamed).then(|| patch('-', from)),
        });
        old += run.iter().filter(|l| l.starts_with('-')).count();
        new += run.iter().filter(|l| l.starts_with('+')).count();
        at = end;
    }
    parts
}

/// The numbers of a line in the old and in the new file. A line that changed has only one.
pub fn both_lines(diff: &str, old: bool, line: usize) -> (Option<usize>, Option<usize>) {
    let alone = if old { (Some(line), None) } else { (None, Some(line)) };
    let (mut at_old, mut at_new) = (0, 0);
    for text in diff.lines().skip_while(|l| !l.starts_with("@@")) {
        if text.starts_with("@@") {
            let start = |sign: char| {
                let number = text.split_once(sign).map_or("", |(_, rest)| rest);
                let end = number.find(|c: char| !c.is_ascii_digit());
                number[..end.unwrap_or(number.len())].parse().unwrap_or(1)
            };
            (at_old, at_new) = (start('-'), start('+'));
            continue;
        }
        if text.starts_with('\\') {
            continue;
        }
        let (removed, added) = (text.starts_with('-'), text.starts_with('+'));
        let here = if old { at_old } else { at_new };
        if here == line && !removed && !added {
            return (Some(at_old), Some(at_new));
        }
        at_old += usize::from(!added);
        at_new += usize::from(!removed);
    }
    alone
}

/// Whether a line of the old or the new file is in the diff.
pub fn has_line(diff: &str, old: bool, line: usize) -> bool {
    let hunks = diff.lines().filter(|l| l.starts_with("@@"));
    let sign = if old { '-' } else { '+' };
    hunks.filter_map(|l| l.split_once(sign)).any(|(_, rest)| {
        let range = rest.split(' ').next().unwrap_or_default();
        let (start, count) = range.split_once(',').unwrap_or((range, "1"));
        let start: usize = start.parse().unwrap_or(0);
        let count: usize = count.parse().unwrap_or(0);
        (start..start + count).contains(&line)
    })
}

/// The changed lines from one line of the view to another. A line is given by its number and
/// whether it is one of the old file. With `alone` only lines of that file count.
pub fn between(
    diff: &str,
    from: (bool, usize),
    to: (bool, usize),
    alone: bool,
) -> std::collections::HashSet<(bool, usize)> {
    let mut found = std::collections::HashSet::new();
    let (mut old, mut new) = (0, 0);
    // A selection may go up as well as down.
    let (mut one, mut other) = (false, false);
    for text in diff.lines().skip_while(|l| !l.starts_with("@@")) {
        if text.starts_with("@@") {
            let start = |sign: char| {
                let number = text.split_once(sign).map_or("", |(_, rest)| rest);
                let end = number.find(|c: char| !c.is_ascii_digit());
                number[..end.unwrap_or(number.len())].parse().unwrap_or(1)
            };
            (old, new) = (start('-'), start('+'));
            continue;
        }
        if text.starts_with('\\') {
            continue;
        }
        let (removed, added) = (text.starts_with('-'), text.starts_with('+'));
        let is = |place: (bool, usize)| match place.0 {
            true => !added && place.1 == old,
            false => !removed && place.1 == new,
        };
        one |= is(from);
        other |= is(to);
        if (one || other) && (removed || added) && (!alone || removed == from.0) {
            found.insert((removed, if removed { old } else { new }));
        }
        if one && other {
            return found;
        }
        old += usize::from(!added);
        new += usize::from(!removed);
    }
    // One end is not in the diff, so nobody knows what was meant.
    std::collections::HashSet::new()
}

/// Some changed lines of one file's diff as a part of their own. `None` if none of them changed,
/// or if the file can only be taken as a whole. Lines are given as `lines_with` gives them.
pub fn pick(diff: &str, wanted: impl Fn(bool, usize) -> bool) -> Option<Part> {
    let mut lines: Vec<String> = Vec::new();
    for line in diff.split_inclusive('\n') {
        match lines.last_mut() {
            Some(last) if line.starts_with('\\') => last.push_str(line),
            _ => lines.push(line.to_owned()),
        }
    }
    let start = lines.iter().position(|l| l.starts_with("@@"))?;
    let (header, body) = lines.split_at(start);
    let has = |start: &str| header.iter().any(|l| l.starts_with(start));
    if has("deleted file") || has("rename from") {
        return None;
    }
    let (from, to) = (
        header.iter().find(|l| l.starts_with("--- "))?,
        header.iter().find(|l| l.starts_with("+++ "))?,
    );
    let same = to.replacen("+++ ", "--- ", 1).replacen("b/", "a/", 1);
    // A new file has to be made first, but is there when lines are taken out of it.
    let made = match has("new file") {
        true => header.concat(),
        false => format!("{from}{to}"),
    };
    let (mut take, mut undo) = (made, String::new());
    let mut whole = true;
    // How many lines the parts before have added, on the side that is made up.
    let mut shift = [0_isize; 2];
    let mut first = None;
    let mut at = 0;
    while at < body.len() {
        let head = &body[at];
        let number = |sign: char| -> usize {
            let rest = head.split_once(sign).map_or("", |(_, rest)| rest);
            let end = rest.find(|c: char| !c.is_ascii_digit());
            rest[..end.unwrap_or(rest.len())].parse().unwrap_or(1)
        };
        let (mut old, mut new) = (number('-').max(1), number('+').max(1));
        let (old_start, new_start) = (old, new);
        let hunk = body[at + 1..].iter().take_while(|l| !l.starts_with("@@"));
        let (mut forth, mut back) = (String::new(), String::new());
        // Lines on the old and the new side of both patches.
        let mut sizes = [0; 4];
        let mut any = false;
        let mut length = 0;
        for line in hunk {
            length += 1;
            let (removed, added) = (line.starts_with('-'), line.starts_with('+'));
            let place = if removed { old } else { new };
            let chosen = (removed || added) && wanted(removed, place);
            whole &= chosen || !(removed || added);
            if chosen {
                any = true;
                first.get_or_insert((removed, place));
            }
            let context = format!(" {}", line.get(1..).unwrap_or("\n"));
            let (kept, gone) = (line.clone(), String::new());
            // What is not chosen has not happened in the one, and stays done in the other.
            let (f, b) = match (chosen, removed, added) {
                (true, ..) => (kept.clone(), kept),
                (_, true, _) => (context, gone),
                (_, _, true) => (gone, context),
                _ => (context.clone(), context),
            };
            for (n, text) in [&f, &b].into_iter().enumerate() {
                sizes[n * 2] += usize::from(text.starts_with([' ', '-']));
                sizes[n * 2 + 1] += usize::from(text.starts_with([' ', '+']));
            }
            forth.push_str(&f);
            back.push_str(&b);
            old += usize::from(!added);
            new += usize::from(!removed);
        }
        if any {
            let range = |start: usize, count: usize| format!("{},{count}", start - usize::from(count == 0));
            let moved = |start: usize, by: isize| start.saturating_add_signed(by).max(1);
            take.push_str(&format!(
                "@@ -{} +{} @@\n{forth}",
                range(old_start, sizes[0]),
                range(moved(old_start, shift[0]), sizes[1])
            ));
            undo.push_str(&format!(
                "@@ -{} +{} @@\n{back}",
                range(moved(new_start, -shift[1]), sizes[2]),
                range(new_start, sizes[3])
            ));
            shift[0] += sizes[1] as isize - sizes[0] as isize;
            shift[1] += sizes[3] as isize - sizes[2] as isize;
        }
        at += length + 1;
    }
    // Without any of its lines a new file is not there at all.
    let undo = match whole && has("new file") {
        true => header.concat() + &undo,
        false => format!("{same}{to}{undo}"),
    };
    let (removed, line) = first?;
    Some(Part {
        line,
        removed,
        undo,
        take: Some(take),
    })
}

/// Lines that differ: those of the old text, and those of the new one in their place.
pub fn changed_lines(old: &str, new: &str) -> Vec<(Range<usize>, Range<usize>)> {
    let diff = similar::TextDiff::from_lines(old, new);
    let changes = diff
        .ops()
        .iter()
        .filter(|op| op.tag() != similar::DiffTag::Equal);
    changes.map(|op| (op.old_range(), op.new_range())).collect()
}

/// Where a piece of a text is after the text was edited. `None` if the edit goes over one of
/// its ends.
pub fn moved(piece: &Range<usize>, before: &str, after: &str) -> Option<Range<usize>> {
    let same = |a: &(u8, u8)| a.0 == a.1;
    let start = before.bytes().zip(after.bytes()).take_while(same).count();
    let room = before.len().min(after.len()) - start;
    let ends = before.bytes().rev().zip(after.bytes().rev());
    let end = before.len() - ends.take(room).take_while(same).count();
    let shift = |at: usize| at + after.len() - before.len();
    if start >= piece.end {
        Some(piece.clone())
    } else if end <= piece.start {
        Some(shift(piece.start)..shift(piece.end))
    } else if start >= piece.start && end <= piece.end {
        Some(piece.start..shift(piece.end))
    } else {
        None
    }
}

/// Path as shown to people: relative to the workspace when it is inside.
pub fn display_path(path: &str, cwd: &Path) -> String {
    Path::new(path)
        .strip_prefix(cwd)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_a_diff_are_found() {
        let diff = "diff --git a/find b/find\n--- a/find\n+++ b/find\n@@ -3,3 +5,3 @@ find\n keep\n\
                    -Find me\n+find you\n last find\n\\ No newline at end of file\n@@ -20 +30 @@\n-x\n+FIND\n";
        let found = [(true, 4), (false, 6), (false, 7), (false, 30)];
        assert_eq!(lines_with(diff, "find"), found);
    }

    #[test]
    fn changed_lines_are_paired() {
        let pairs = changed_lines("a\nb\nc\n", "a\nx\ny\nc\nd\n");
        assert_eq!(pairs, [(1..2, 1..3), (3..3, 4..5)]);
        assert_eq!(changed_lines("a\nb\n", "b\n"), [(0..1, 0..0)]);
    }

    #[test]
    fn parts_of_two_hunks_and_a_whole_new_file() {
        let text = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1,3 @@\n a\n+b\n+c\n@@ -9 +11,2 @@\n x\n+y\n";
        let part = pick(text, |_, _| true).unwrap();
        assert!(part.take.unwrap().contains("@@ -9,1 +11,2 @@"));
        assert!(part.undo.contains("@@ -9,1 +11,2 @@"));
        let part = pick(text, |_, line| line != 2).unwrap();
        assert!(part.take.unwrap().contains("@@ -9,1 +10,2 @@"));
        assert!(part.undo.contains("@@ -10,1 +11,2 @@"));
        let text = "diff --git a/f b/f\nnew file mode 100644\n--- /dev/null\n+++ b/f\n@@ -0,0 +1,2 @@\n+a\n+b\n";
        assert!(pick(text, |_, _| true).unwrap().undo.contains("--- /dev/null"));
        assert!(pick(text, |_, line| line == 1).unwrap().undo.contains("--- a/f"));
    }

    #[test]
    fn a_piece_stays_with_its_text() {
        let text = "one two three";
        let at = |after: &str| moved(&(4..7), text, after).map(|r| after[r].to_owned());
        assert_eq!(at("zero one two three"), Some("two".into()));
        assert_eq!(at("one two three four"), Some("two".into()));
        assert_eq!(at("one twenty two three"), Some("twenty two".into()));
        assert_eq!(at("one tw three"), Some("tw".into()));
        assert_eq!(at("on three"), None);
    }

    #[test]
    fn changed_places_are_those_of_the_new_file() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\n";
        let of = |new: &str| {
            let found = places(&file_diff("a", Some(old), Some(new)));
            assert!(found.iter().all(|place| place.part.is_some()));
            let short = |place: Place| (place.rows, place.gone.concat());
            found.into_iter().map(short).collect::<Vec<_>>()
        };
        assert_eq!(
            of("a\nB\nB2\nd\ne\nf\ng\nh\ni\nj\nk\nl\n"),
            [(1..3, "bc".into()), (11..12, "".into())]
        );
        assert_eq!(of("a\nd\ne\nf\ng\nh\ni\nj\nk\n"), [(1..1, "bc".into())]);
        assert_eq!(of("a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n"), [(10..10, "k".into())]);
        let new = places(&file_diff("a", None, Some("one\ntwo")));
        assert_eq!((new[0].rows.clone(), &new[0].part), (0..2, &None));
        let empty = places(&file_diff("a", Some("one\n"), Some("")));
        assert_eq!((empty[0].rows.clone(), empty[0].gone.concat()), (0..0, "one".into()));
    }

    #[test]
    fn new_changed_deleted_and_equal() {
        let new = file_diff("a.txt", None, Some("one\ntwo\n"));
        assert!(
            new.contains("new file mode") && new.contains("--- /dev/null") && new.contains("+two")
        );
        assert_eq!(stats(&new), (2, 0));
        let changed = file_diff("a.txt", Some("one\n--- x\n"), Some("one\nthree\n"));
        assert_eq!(stats(&changed), (1, 1));
        assert!(file_diff("a.txt", Some("one\n"), None).contains("+++ /dev/null"));
        assert_eq!(file_diff("a.txt", Some("x"), Some("x")), "");
    }

    #[test]
    fn a_selection_can_go_up() {
        let diff = "@@ -1,3 +1,4 @@\n a\n-b\n+B\n+C\n c\n";
        let down = between(diff, (true, 2), (false, 3), false);
        assert_eq!(down, [(true, 2), (false, 2), (false, 3)].into());
        assert_eq!(between(diff, (false, 3), (true, 2), false), down);
        assert!(between(diff, (false, 3), (false, 40), false).is_empty());
    }
}
