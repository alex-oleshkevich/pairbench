//! Trying out how an element of a page could look, and telling an agent what was changed.
//! Nothing but the open page changes; loading it again undoes everything.

use super::{Hub, WHO};
use anyhow::{Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};

/// The properties that can be changed, in the order they are shown.
pub const PROPERTIES: [&str; 21] = [
    "color",
    "background-color",
    "font-family",
    "font-size",
    "font-weight",
    "line-height",
    "letter-spacing",
    "text-align",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "gap",
    "border-radius",
    "width",
    "height",
    "opacity",
];

/// The element that is being changed.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Look {
    pub selector: String,
    pub html: String,
    /// The React components it is in, the outer one first.
    pub components: Vec<String>,
    /// x, y, width and height in CSS pixels.
    pub rect: [f64; 4],
    /// None if there are other elements in it.
    pub text: Option<String>,
    /// The values of `PROPERTIES` as they are now.
    pub styles: Vec<String>,
    /// There is another element around it.
    pub inside: bool,
}

impl Look {
    pub fn style(&self, name: &str) -> &str {
        let at = PROPERTIES.iter().position(|p| *p == name);
        at.and_then(|at| self.styles.get(at))
            .map_or("", String::as_str)
    }
}

/// Something that looks different from how the page came.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Change {
    pub selector: String,
    pub components: Vec<String>,
    /// A property, or `text`.
    pub name: String,
    pub before: String,
    pub after: String,
}

/// What the page says after each step.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Draft {
    pub look: Option<Look>,
    pub changes: Vec<Change>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Takes the element at a place of the visible page.
    At(f64, f64),
    /// Takes the element around the one that is taken.
    Out,
    /// Changes `text` or one of `PROPERTIES`. Empty gives back what was there.
    Set(String, String),
    /// Gives back one of the changes, by its number.
    Undo(usize),
    UndoAll,
    /// Only looks, such as after the page has moved.
    Look,
}

const DESIGN: &str = r#"((step, a, b) => {
  const names = NAMES;
  const all = window.__debilDesign ||= { now: null, changes: [] };
  const back = c => {
    if (c.name === 'text') write(c.element, c.before);
    else if (c.inline) c.element.style.setProperty(c.name, c.inline, c.rank);
    else c.element.style.removeProperty(c.name);
  };
  const write = (e, text) => {
    // The page may hold on to its piece of text.
    if (e.childNodes.length === 1) e.firstChild.data = text; else e.textContent = text;
    // Without any it would not count as text any more.
    if (!e.firstChild) e.append('');
  };
  const plain = e => e.childNodes.length > 0 && [...e.childNodes].every(n => n.nodeType === 3);
  let e = all.now;
  if (step === 'at') { e = document.elementFromPoint(a, b); if (!e) return JSON.stringify({ look: null, changes: [] }); }
  if (step === 'out' && e?.parentElement) e = e.parentElement;
  if (e && !e.isConnected) e = null;
  all.now = e;
  all.changes = all.changes.filter(c => c.element.isConnected);
  if (step === 'undo') all.changes.splice(a, 1).forEach(back);
  if (step === 'all') all.changes.splice(0).reverse().forEach(back);
  if (step === 'set') {
    if (!e) return 'The element is gone. Pick it again.';
    let at = all.changes.findIndex(c => c.element === e && c.name === a);
    if (a !== 'text' && b && !CSS.supports(a, b)) return `“${b}” is no value for ${a}.`;
    if (a === 'text' && !plain(e)) return 'There are other elements in it. Pick the one with the text.';
    if (!b && a !== 'text') { if (at >= 0) all.changes.splice(at, 1).forEach(back); }
    else {
      if (at < 0) {
        const before = a === 'text' ? e.textContent : getComputedStyle(e).getPropertyValue(a);
        all.changes.push({
          element: e, name: a, before, selector: path(e), components: components(e),
          inline: e.style.getPropertyValue(a), rank: e.style.getPropertyPriority(a),
        });
        at = all.changes.length - 1;
      }
      const c = all.changes[at];
      c.after = b;
      if (a === 'text') write(e, b); else e.style.setProperty(a, b, 'important');
      const now = a === 'text' ? b : getComputedStyle(e).getPropertyValue(a);
      if (now === c.before) all.changes.splice(at, 1).forEach(back);
    }
  }
  const look = () => {
    const r = e.getBoundingClientRect(), own = getComputedStyle(e);
    return {
      selector: path(e), html: e.outerHTML.slice(0, 2000), components: components(e),
      rect: [r.x, r.y, r.width, r.height], text: plain(e) ? e.textContent : null,
      styles: names.map(n => own.getPropertyValue(n)), inside: !!e.parentElement,
    };
  };
  const told = ({ selector, components, name, before, after }) => ({ selector, components, name, before, after });
  return JSON.stringify({ look: e ? look() : null, changes: all.changes.map(told) });
})"#;

impl Hub {
    pub async fn design(&self, id: &str, step: Step) -> Result<Draft> {
        let (name, a, b) = match step {
            Step::At(x, y) => ("at", json!(x), json!(y)),
            Step::Out => ("out", Value::Null, Value::Null),
            Step::Set(name, value) => ("set", json!(name), json!(value)),
            Step::Undo(at) => ("undo", json!(at), Value::Null),
            Step::UndoAll => ("all", Value::Null, Value::Null),
            Step::Look => ("look", Value::Null, Value::Null),
        };
        let body = DESIGN.replacen("NAMES", &json!(PROPERTIES).to_string(), 1);
        let script = format!("(() => {{ {WHO}\nreturn {body}('{name}', {a}, {b}) }})()");
        let told = self.evaluate(id, &script).await?;
        let told = told.as_str().unwrap_or_default();
        match serde_json::from_str(told) {
            Ok(draft) => Ok(draft),
            // It says in words what is wrong.
            Err(_) if !told.starts_with('{') && !told.is_empty() => bail!("{told}"),
            Err(error) => Err(error.into()),
        }
    }
}

/// The request to an agent to make the changes for good.
pub fn wish(url: &str, changes: &[Change]) -> String {
    let mut text = format!("I tried these changes on {url}. Make them in the source:\n");
    let mut last = None;
    for change in changes {
        if last != Some(&change.selector) {
            text += &format!("\n`{}`", change.selector);
            if !change.components.is_empty() {
                text += &format!(" in the component {}", change.components.join(" > "));
            }
            text += ":\n";
            last = Some(&change.selector);
        }
        text += &format!("- {}: `{}` → `{}`\n", change.name, change.before, change.after);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wish_groups_the_changes_of_an_element() {
        let change = |selector: &str, name: &str, before: &str, after: &str| Change {
            selector: selector.into(),
            components: vec!["App".into(), "Title".into()],
            name: name.into(),
            before: before.into(),
            after: after.into(),
        };
        let changes = [
            change("#a", "color", "red", "blue"),
            change("#a", "text", "Hi", "Hello"),
            change("#b", "gap", "0px", "4px"),
        ];
        let text = wish("http://localhost/", &changes);
        assert!(text.contains(
            "`#a` in the component App > Title:\n- color: `red` → `blue`\n- text: `Hi` → `Hello`\n\n`#b`"
        ), "{text}");
    }
}
