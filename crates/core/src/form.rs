//! What MCP servers ask people: a small form, or a page to open ("elicitation").

use crate::event::{Answer, Expect, Question, RequestKind};
use serde_json::{Map, Value, json};

/// The heading, the reason and the kind of a request, from the parameters of
/// `elicitation/create`.
pub fn request(server: &str, params: &Value) -> (String, String, RequestKind) {
    let message = params["message"].as_str().unwrap_or_default().to_owned();
    if let Some(url) = params["url"].as_str().filter(|_| params["mode"] == "url") {
        let kind = RequestKind::Link { url: url.into() };
        return (format!("{server} wants to open a page"), message, kind);
    }
    let questions = questions(&params["requestedSchema"]);
    if questions.is_empty() {
        let kind = RequestKind::Other {
            subject: String::new(),
            detail: message,
        };
        return (format!("Allow {server}?"), String::new(), kind);
    }
    (
        format!("{server} asks"),
        message,
        RequestKind::Questions { questions },
    )
}

/// The result of `elicitation/create`.
pub fn result(params: &Value, answer: &Answer) -> Value {
    match answer {
        Answer::Allow { .. } if params["mode"] == "url" => json!({ "action": "accept" }),
        Answer::Allow { .. } => json!({ "action": "accept", "content": {} }),
        Answer::Questions(answers) => {
            let content = content(&params["requestedSchema"], answers);
            json!({ "action": "accept", "content": content })
        }
        _ => json!({ "action": "decline" }),
    }
}

fn fields(schema: &Value) -> impl Iterator<Item = (&String, &Value)> {
    schema["properties"].as_object().into_iter().flatten()
}

/// What is sent and what is shown, for every choice of a field.
fn choices(field: &Value) -> Vec<(Value, String)> {
    let field = if field["type"] == "array" {
        &field["items"]
    } else {
        field
    };
    let titled = field["oneOf"].as_array().or(field["anyOf"].as_array());
    if let Some(titled) = titled {
        let choice = |c: &Value| {
            let name = c["title"].as_str().or(c["const"].as_str());
            Some((c["const"].clone(), name?.to_owned()))
        };
        return titled.iter().filter_map(choice).collect();
    }
    let names = &field["enumNames"];
    let values = field["enum"].as_array().into_iter().flatten().enumerate();
    values
        .map(|(n, value)| {
            let name = names[n].as_str().or(value.as_str());
            (value.clone(), name.unwrap_or_default().to_owned())
        })
        .collect()
}

fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(true) => "Yes".into(),
        Value::Bool(false) => "No".into(),
        Value::Array(all) => all.iter().map(plain).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

fn questions(schema: &Value) -> Vec<Question> {
    let required = |name: &str| {
        let mut list = schema["required"].as_array().into_iter().flatten();
        list.any(|r| r == name)
    };
    fields(schema)
        .map(|(name, field)| {
            let mut text = field["title"].as_str().unwrap_or(name).to_owned();
            if let Some(about) = field["description"].as_str() {
                text.push_str(&format!(": {about}"));
            }
            let default = &field["default"];
            if !default.is_null() {
                let list = choices(field);
                let known = list.iter().find(|(value, _)| value == default);
                let shown = known.map_or_else(|| plain(default), |(_, name)| name.clone());
                text.push_str(&format!(" ({shown} if empty)"));
            } else if !required(name) {
                text.push_str(" (optional)");
            }
            let options: Vec<(String, String)> = match field["type"].as_str() {
                Some("boolean") => ["Yes", "No"].map(|o| (o.into(), String::new())).into(),
                _ => (choices(field).into_iter())
                    .map(|(_, name)| (name, String::new()))
                    .collect(),
            };
            let expect = match field["type"].as_str() {
                Some("number") => Expect::Number,
                Some("integer") => Expect::Whole,
                _ if options.is_empty() => Expect::Text,
                _ => Expect::Choice,
            };
            Question {
                id: name.clone(),
                header: String::new(),
                text,
                options,
                multiple: field["type"] == "array",
                secret: false,
                expect,
                required: required(name) && default.is_null(),
            }
        })
        .collect()
}

/// The answers in the types the server asked for. Fields left empty are left out.
fn content(schema: &Value, answers: &[Vec<String>]) -> Value {
    let mut map = Map::new();
    for ((name, field), answer) in fields(schema).zip(answers) {
        let list = choices(field);
        let value = |text: &String| {
            let known = list.iter().find(|(_, name)| name == text);
            known.map_or_else(|| json!(text), |(value, _)| value.clone())
        };
        let first = answer.first();
        let value = match (field["type"].as_str(), first) {
            (_, None) => match &field["default"] {
                Value::Null => continue,
                default => default.clone(),
            },
            (Some("array"), _) => answer.iter().map(value).collect(),
            (Some("boolean"), Some(text)) => json!(text == "Yes"),
            (Some("integer"), Some(text)) => match text.trim().parse::<i64>() {
                Ok(number) => json!(number),
                Err(_) => json!(text),
            },
            (Some("number"), Some(text)) => match text.trim().parse::<f64>() {
                Ok(number) => json!(number),
                Err(_) => json!(text),
            },
            (_, Some(text)) => value(text),
        };
        map.insert(name.clone(), value);
    }
    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_form_becomes_questions_and_its_answers_an_object() {
        let params = json!({ "message": "Book a table", "requestedSchema": {
            "type": "object", "required": ["name", "size"], "properties": {
                "name": { "type": "string", "title": "Name", "description": "For the list" },
                "guests": { "type": "integer", "default": 2 },
                "size": { "type": "string", "enum": ["s", "l"], "enumNames": ["Small", "Large"] },
                "extras": { "type": "array", "items": { "anyOf": [
                    { "const": "w", "title": "Window" }, { "const": "q", "title": "Quiet" }] } },
                "gift": { "type": "boolean" }
        } } });
        let (title, reason, kind) = request("booking", &params);
        assert_eq!(
            (title.as_str(), reason.as_str()),
            ("booking asks", "Book a table")
        );
        let RequestKind::Questions { questions } = kind else {
            panic!("{kind:?}")
        };
        // JSON objects are sorted here, so look the fields up.
        let field = |name: &str| questions.iter().find(|q| q.id == name).unwrap();
        assert_eq!(field("name").text, "Name: For the list");
        assert!(field("name").required && field("name").problem(&[]).is_some());
        assert_eq!(field("guests").text, "guests (2 if empty)");
        assert!(field("guests").problem(&["two".into()]).is_some());
        assert!(field("guests").problem(&["3".into()]).is_none());
        assert_eq!(field("size").options[1].0, "Large");
        assert_eq!(field("gift").text, "gift (optional)");
        assert!(field("extras").multiple);

        let answers: Vec<Vec<String>> = questions
            .iter()
            .map(|q| match q.id.as_str() {
                "name" => vec!["Ann".into()],
                "size" => vec!["Large".into()],
                "extras" => vec!["Quiet".into()],
                _ => vec![],
            })
            .collect();
        assert_eq!(
            result(&params, &Answer::Questions(answers)),
            json!({ "action": "accept", "content":
                { "name": "Ann", "guests": 2, "size": "l", "extras": ["q"] } })
        );
        assert_eq!(
            result(&params, &Answer::Deny { feedback: None }),
            json!({ "action": "decline" })
        );
    }

    #[test]
    fn pages_and_plain_confirmations() {
        let params = json!({ "mode": "url", "url": "https://a.example/pay", "message": "Pay" });
        let (_, _, kind) = request("shop", &params);
        assert!(matches!(kind, RequestKind::Link { url, .. } if url == "https://a.example/pay"));
        let allow = Answer::Allow { command: None };
        assert_eq!(result(&params, &allow), json!({ "action": "accept" }));
        let (_, _, kind) = request("shop", &json!({ "message": "Sure?" }));
        assert!(matches!(kind, RequestKind::Other { detail, .. } if detail == "Sure?"));
    }
}
