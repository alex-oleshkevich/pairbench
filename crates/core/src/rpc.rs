//! Client side of newline-delimited JSON-RPC, as Codex speaks it.
//!
//! Responses come out of the same ordered stream as notifications. A turn's final
//! response therefore cannot overtake the updates the agent sent before it.

use crate::process::{Launch, LineProcess};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::time::Duration;

#[derive(Debug)]
pub enum Message {
    Notification {
        method: String,
        params: Value,
    },
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Response {
        id: i64,
        result: Result<Value, String>,
    },
}

pub struct Rpc {
    pub process: LineProcess,
    buffered: VecDeque<Message>,
    next_id: i64,
}

impl Rpc {
    pub fn spawn(launch: &Launch) -> Result<Self> {
        Ok(Self {
            process: LineProcess::spawn(launch)?,
            buffered: VecDeque::new(),
            next_id: 0,
        })
    }

    /// Codex leaves out the `jsonrpc` member.
    fn send(&self, value: Value) {
        self.process.send(&value);
    }

    pub fn request(&mut self, method: &str, params: Value) -> i64 {
        self.next_id += 1;
        self.send(json!({ "id": self.next_id, "method": method, "params": params }));
        self.next_id
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.send(json!({ "method": method, "params": params }));
    }

    pub fn respond(&self, id: &Value, result: Value) {
        self.send(json!({ "id": id, "result": result }));
    }

    pub fn respond_error(&self, id: &Value, code: i64, message: &str) {
        self.send(json!({ "id": id, "error": { "code": code, "message": message } }));
    }

    async fn read(&mut self) -> Option<Message> {
        loop {
            let mut value = self.process.next().await?;
            let params = value
                .get_mut("params")
                .map(Value::take)
                .unwrap_or(Value::Null);
            let method = value
                .get("method")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let id = value.get("id").filter(|id| !id.is_null()).cloned();
            return Some(match (method, id) {
                (Some(method), Some(id)) => Message::Request { id, method, params },
                (Some(method), None) => Message::Notification { method, params },
                (None, Some(id)) => {
                    let Some(id) = id.as_i64() else { continue };
                    let result = match value.get("error") {
                        Some(error) if !error.is_null() => Err(error_text(error)),
                        _ => Ok(value
                            .get_mut("result")
                            .map(Value::take)
                            .unwrap_or(Value::Null)),
                    };
                    Message::Response { id, result }
                }
                (None, None) => continue,
            });
        }
    }

    /// Next message in arrival order. Cancel-safe.
    pub async fn next(&mut self) -> Option<Message> {
        match self.buffered.pop_front() {
            Some(message) => Some(message),
            None => self.read().await,
        }
    }

    pub fn take_buffered(&mut self) -> Option<Message> {
        self.buffered.pop_front()
    }

    /// Sends a request and waits for its response, keeping everything else for `next`.
    pub async fn call(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let wanted = self.request(method, params);
        let wait = async {
            while let Some(message) = self.read().await {
                match message {
                    Message::Response { id, result } if id == wanted => {
                        return result.map_err(|e| anyhow!(e));
                    }
                    other => self.buffered.push_back(other),
                }
            }
            bail!("connection closed")
        };
        match tokio::time::timeout(timeout, wait).await {
            Ok(result) => result,
            Err(_) => bail!("no answer to “{method}” within {}s", timeout.as_secs()),
        }
    }
}

pub fn error_text(error: &Value) -> String {
    let message = error["message"].as_str().unwrap_or("unknown error");
    let data = &error["data"];
    let detail = [
        data,
        &data["details"],
        &data["message"],
        &data["error"]["message"],
    ]
    .into_iter()
    .find_map(Value::as_str);
    let detail = detail
        .map(str::to_owned)
        .or_else(|| (!data.is_null()).then(|| data.to_string()))
        .unwrap_or_default();
    // Some agents put the same sentence in both places.
    if detail.is_empty() || message.contains(&detail) {
        message.to_owned()
    } else {
        format!("{message}: {detail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_told_once() {
        let error = |data: Value| {
            error_text(&json!({ "code": 1, "message": "no such model", "data": data }))
        };
        assert_eq!(error(Value::Null), "no such model");
        assert_eq!(
            error(json!({ "error": { "kind": "x", "message": "no such model" } })),
            "no such model"
        );
        assert_eq!(error(json!("try another")), "no such model: try another");
        assert_eq!(
            error(json!({ "status": 402 })),
            "no such model: {\"status\":402}"
        );
    }
}
