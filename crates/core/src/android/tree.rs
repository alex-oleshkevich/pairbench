//! What is on the screen, as Android tells it to programs that read it aloud.

use anyhow::{Context as _, Result, bail};
use roxmltree::Node;

const MOST: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Element {
    pub kind: &'static str,
    pub name: String,
    /// The last part of its resource id.
    pub id: String,
    pub states: Vec<&'static str>,
    pub can_press: bool,
    /// In parts of the upright screen.
    pub area: [f32; 4],
}

fn flag(node: Node, name: &str) -> bool {
    node.attribute(name) == Some("true")
}

fn own_name(node: Node) -> String {
    let words = [
        node.attribute("text"),
        node.attribute("content-desc"),
        node.attribute("hint"),
    ];
    let first = words
        .into_iter()
        .flatten()
        .find(|word| !word.trim().is_empty());
    let name = first
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    name.chars().take(160).collect()
}

fn can_press(node: Node) -> bool {
    ["clickable", "checkable", "long-clickable"]
        .iter()
        .any(|name| flag(node, name))
}

/// The words inside of something that has none itself, such as a row of a list.
fn inner_name(node: Node) -> String {
    let mut parts = vec![];
    for child in node
        .children()
        .filter(|child| child.is_element() && !can_press(*child))
    {
        let own = own_name(child);
        parts.push(if own.is_empty() {
            inner_name(child)
        } else {
            own
        });
    }
    parts.retain(|part| !part.is_empty());
    parts.join(", ").chars().take(160).collect()
}

fn kind(node: Node) -> &'static str {
    let class = node.attribute("class").unwrap_or_default();
    match class.rsplit('.').next().unwrap_or_default() {
        "EditText" | "AutoCompleteTextView" => "field",
        "CheckBox" => "checkbox",
        "Switch" | "ToggleButton" | "SwitchCompat" => "switch",
        "RadioButton" => "radio",
        "SeekBar" => "slider",
        _ if can_press(node) => "button",
        _ if flag(node, "scrollable") => "list",
        "ImageView" => "picture",
        _ => "text",
    }
}

/// `[0,66][1080,2400]`
fn bounds(node: Node) -> Option<[f32; 4]> {
    let text = node.attribute("bounds")?;
    let mut numbers = text
        .split(['[', ']', ','])
        .filter(|n| !n.is_empty())
        .map(|n| n.parse::<f32>());
    let mut next = || numbers.next()?.ok();
    let (left, top, right, bottom) = (next()?, next()?, next()?, next()?);
    (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
}

pub(super) fn read(dump: &str, size: (u32, u32)) -> Result<Vec<Element>> {
    let start = dump.find("<?xml").or_else(|| dump.find("<hierarchy"));
    let end = dump
        .rfind("</hierarchy>")
        .filter(|end| start.is_some_and(|start| start < *end));
    let (Some(start), Some(end)) = (start, end) else {
        if dump.contains("idle state") {
            bail!(
                "The screen never stands still, so Android cannot list what is on it. Use screenshot, and press with x and y"
            );
        }
        bail!(
            "Android did not tell what is on the screen: {}",
            dump.chars().take(200).collect::<String>()
        );
    };
    let document = roxmltree::Document::parse(&dump[start..end + "</hierarchy>".len()])
        .context("the list of what is on the screen is broken")?;
    let root = document.root_element();
    let rotation = root
        .attribute("rotation")
        .and_then(|r| r.parse().ok())
        .unwrap_or(0u8);
    let (width, height) = match rotation % 2 {
        1 => (size.1 as f32, size.0 as f32),
        _ => (size.0 as f32, size.1 as f32),
    };
    let mut found = vec![];
    collect(root, false, &mut |node, named| {
        let Some([x, y, w, h]) = bounds(node) else {
            return;
        };
        let kind = kind(node);
        let own = own_name(node);
        let name = match own.is_empty() && can_press(node) {
            true => inner_name(node),
            false => own,
        };
        // Words that already name the button around them.
        if named && !can_press(node)
            || name.is_empty() && !can_press(node) && !matches!(kind, "field" | "list")
        {
            return;
        }
        let states = [
            ("checked", flag(node, "checked")),
            (
                "not checked",
                flag(node, "checkable") && !flag(node, "checked"),
            ),
            ("chosen", flag(node, "selected")),
            ("focused", flag(node, "focused") && kind == "field"),
            ("off", node.attribute("enabled") == Some("false")),
            ("password", flag(node, "password")),
        ];
        let id = node.attribute("resource-id").unwrap_or_default();
        let (left, top) = super::upright((x / width, y / height), rotation);
        let (right, bottom) = super::upright(((x + w) / width, (y + h) / height), rotation);
        found.push(Element {
            kind,
            name,
            id: id.rsplit('/').next().unwrap_or_default().into(),
            states: states
                .into_iter()
                .filter(|(_, on)| *on)
                .map(|(name, _)| name)
                .collect(),
            can_press: can_press(node) || kind == "field",
            area: [
                left.min(right),
                top.min(bottom),
                (right - left).abs(),
                (bottom - top).abs(),
            ],
        });
    });
    Ok(found)
}

fn collect(node: Node, named: bool, add: &mut impl FnMut(Node, bool)) {
    for child in node.children().filter(Node::is_element) {
        add(child, named);
        let names_itself = can_press(child) && own_name(child).is_empty();
        collect(child, names_itself || named && !can_press(child), add);
    }
}

fn line(number: usize, element: &Element) -> String {
    let mut line = format!("{number} {}", element.kind);
    if !element.name.is_empty() {
        line.push_str(&format!(" “{}”", element.name));
    }
    if !element.id.is_empty() {
        line.push_str(&format!(" #{}", element.id));
    }
    if !element.states.is_empty() {
        line.push_str(&format!(" ({})", element.states.join(", ")));
    }
    line
}

pub(super) fn list(elements: &[Element]) -> String {
    if elements.is_empty() {
        return "Nothing on the screen has a name. Use screenshot, and press with x and y.".into();
    }
    let mut lines: Vec<String> = elements
        .iter()
        .take(MOST)
        .enumerate()
        .map(|(n, e)| line(n + 1, e))
        .collect();
    if elements.len() > MOST {
        lines.push(format!("and {} more", elements.len() - MOST));
    }
    lines.join("\n")
}

/// The one element with this name: the whole name or id first, then a part of the name.
pub(super) fn find<'a>(elements: &'a [Element], name: &str) -> Result<Option<&'a Element>> {
    let wanted = name.trim().trim_start_matches('#').to_lowercase();
    if wanted.is_empty() {
        bail!("`name` is empty");
    }
    let whole = |e: &&Element| e.name.to_lowercase() == wanted || e.id.to_lowercase() == wanted;
    let part = |e: &&Element| e.name.to_lowercase().contains(&wanted);
    let mut found: Vec<&Element> = elements.iter().filter(whole).collect();
    if found.is_empty() {
        found = elements.iter().filter(part).collect();
    }
    if found.iter().any(|e| e.can_press) {
        found.retain(|e| e.can_press);
    }
    if found.len() > 1 {
        let lines = found.iter().filter_map(|e| {
            let at = elements.iter().position(|other| std::ptr::eq(other, *e))?;
            Some(line(at + 1, e))
        });
        bail!(
            "Several elements are called “{name}”. Give the number of one:\n{}",
            lines.collect::<Vec<_>>().join("\n")
        );
    }
    Ok(found.pop())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = r##"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?><hierarchy rotation="0"><node class="android.widget.FrameLayout" bounds="[0,0][1000,2000]" enabled="true">
        <node class="android.widget.TextView" text="Parcels" bounds="[0,0][500,100]" enabled="true"/>
        <node class="android.view.View" clickable="true" bounds="[0,100][1000,200]" enabled="true"><node class="android.widget.TextView" text="RR 1" bounds="[0,100][500,150]" enabled="true"/><node class="android.widget.TextView" text="Berlin" bounds="[0,150][500,200]" enabled="true"/>
            <node class="android.widget.Button" text="Save" clickable="true" bounds="[900,100][1000,200]" enabled="true"/></node>
        <node class="android.widget.EditText" resource-id="com.x:id/number" text="" hint="Number" clickable="true" focused="true" bounds="[0,300][1000,400]" enabled="true"/>
        <node class="android.widget.Button" text="Save all" resource-id="com.x:id/save" clickable="true" bounds="[0,1800][1000,2000]" enabled="false"/>
        <node class="android.widget.Button" text="Hidden" clickable="true" bounds="[0,0][0,0]" enabled="true"/>
        </node></hierarchy>UI hierchary dumped to: /dev/tty"##;

    #[test]
    fn elements_have_names_a_person_would_use() {
        let elements = read(DUMP, (1000, 2000)).unwrap();
        let expected = "1 text “Parcels”\n2 button “RR 1, Berlin”\n3 button “Save”\n4 field “Number” #number (focused)\n5 button “Save all” #save (off)";
        assert_eq!(list(&elements), expected);
        let [x, y, width, height] = elements[4].area;
        assert!(x == 0. && y == 0.9 && width == 1. && (height - 0.1).abs() < 1e-6);
    }

    #[test]
    fn a_name_finds_one_element_or_asks_which() {
        let elements = read(DUMP, (1000, 2000)).unwrap();
        let found = |name: &str| find(&elements, name).unwrap().map(|e| e.name.as_str());
        // “Save” is also the id of the other one.
        assert!(
            find(&elements, "save")
                .unwrap_err()
                .to_string()
                .contains("5 button")
        );
        assert_eq!(found("berlin"), Some("RR 1, Berlin"));
        assert_eq!(found("#number"), Some("Number"));
        assert_eq!(found("Delete"), None);
    }

    #[test]
    fn a_turned_screen_leads_to_the_upright_place() {
        let dump = r#"<hierarchy rotation="1"><node text="Top left" bounds="[0,0][200,100]"/></hierarchy>"#;
        let area = read(dump, (1000, 2000)).unwrap()[0].area;
        assert_eq!(area.map(|n| (n * 100.).round()), [90., 0., 10., 10.]);
        assert!(
            read("ERROR: could not get idle state.", (1, 1))
                .unwrap_err()
                .to_string()
                .contains("stands still")
        );
        assert!(read("", (1, 1)).is_err());
    }
}
