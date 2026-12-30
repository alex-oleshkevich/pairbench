use crate::words::{fill, t};
use anyhow::{Context as _, Result, anyhow, bail};
use futures_util::{SinkExt as _, StreamExt as _};
use pairbench::look::{Of, Query};
use pairbench::sources::About;
use pairbench::terminal::{Shown, Term};
use pairbench::wire::{BEAT, SILENCE};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::runtime::{Handle, Runtime};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

fn asks_only(body: &Value) -> bool {
    let (name, about) = match body {
        Value::String(name) => (name.as_str(), &Value::Null),
        Value::Object(map) => match map.iter().next() {
            Some((name, about)) => (name.as_str(), about),
            None => return false,
        },
        _ => return false,
    };
    match name {
        "folders" | "models" | "terminals" | "trees" | "project" | "talks" | "flows" | "keys"
        | "vault" | "search" | "artifacts" | "changes" | "commits" | "files" | "size" | "read"
        | "dirty" | "pull" | "pull_log" | "pull_diff" | "pull_of" => true,
        "of" | "pulls" => asks_only(&about["what"]),
        "rules" => about.is_null(),
        "later" => about["what"].is_null(),
        "watch" => about["on"].is_null(),
        "about" => {
            let what = &about["what"];
            matches!(what.as_str(), Some("issues" | "docs"))
                || !what["issue"].is_null()
                || !what["doc"].is_null()
        }
        _ => false,
    }
}

/// Requests to the host. What they return can be awaited in `cx.spawn`.
#[derive(Clone)]
pub struct Api {
    base: String,
    token: String,
    http: reqwest::Client,
    runtime: Handle,
}

impl Api {
    /// `host` is `http://…` or `https://…`.
    pub fn new(host: &str, token: &str, runtime: &Runtime) -> Self {
        Self {
            base: host.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
            http: reqwest::Client::new(),
            runtime: runtime.handle().clone(),
        }
    }

    /// The same, at another host or with another key.
    pub fn at(&self, host: &str, token: &str) -> Self {
        Self {
            base: host.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
            http: self.http.clone(),
            runtime: self.runtime.clone(),
        }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn websocket(&self) -> String {
        self.base.replacen("http", "ws", 1)
    }

    fn ask<T: DeserializeOwned + Send + 'static>(
        &self,
        path: String,
        body: Value,
    ) -> impl Future<Output = Result<T>> + use<T> {
        let mut request = self.http.post(format!("{}{path}", self.base)).json(&body);
        if !self.token.is_empty() {
            request = request.bearer_auth(&self.token);
        }
        let again = asks_only(&body);
        let (done, answer) = oneshot::channel();
        self.runtime.spawn(async move {
            let work = async {
                let request = request.timeout(Duration::from_secs(600));
                let response = loop {
                    let one = request.try_clone().context(t("Хост не отвечает"))?;
                    match one.send().await {
                        Ok(response) => break response,
                        Err(error) if again && !error.is_timeout() && !done.is_closed() => {
                            tokio::time::sleep(Duration::from_secs(1)).await;
                        }
                        Err(error) => return Err(error).context(t("Хост не отвечает")),
                    }
                };
                let status = response.status();
                let text = response.text().await?;
                match serde_json::from_str::<Result<Value, String>>(&text) {
                    Ok(Ok(value)) => Ok(serde_json::from_value(value)?),
                    Ok(Err(error)) => bail!("{}", crate::ui::said(&error)),
                    Err(_) if status == 422 => {
                        bail!(
                            "{}",
                            t("Хост старше этой программы и не понял её. Обновите хост.")
                        )
                    }
                    Err(_) => bail!("{}", fill("Хост ответил {0}", &[&status])),
                }
            };
            let result = work.await;
            let _ = done.send(result);
        });
        async move {
            answer
                .await
                .map_err(|_| anyhow!(t("Программа закрывается")))?
        }
    }

    pub fn worker<T: DeserializeOwned + Send + 'static>(
        &self,
        worker: &str,
        query: Query,
    ) -> impl Future<Output = Result<T>> + use<T> {
        self.ask(format!("/api/worker/{worker}"), json!(query))
    }

    /// `dir` is one of the other folders of the session.
    pub fn session<T: DeserializeOwned + Send + 'static>(
        &self,
        worker: &str,
        session: &str,
        dir: Option<&Path>,
        what: Of,
    ) -> impl Future<Output = Result<T>> + use<T> {
        let query = Query::Of {
            session: session.into(),
            dir: dir.map(Path::to_owned),
            what,
        };
        self.worker(worker, query)
    }

    pub fn project<T: DeserializeOwned + Send + 'static>(
        &self,
        worker: &str,
        project: PathBuf,
        what: About,
    ) -> impl Future<Output = Result<T>> + use<T> {
        self.worker(worker, Query::About { project, what })
    }

    /// The questions are those of `Ask` in `pairbench::host::api`, such as `"keys"`.
    pub fn host<T: DeserializeOwned + Send + 'static, S: Serialize>(
        &self,
        what: S,
    ) -> impl Future<Output = Result<T>> + use<T, S> {
        self.ask("/api/host".into(), json!(what))
    }

    pub fn pair(&self, code: &str, name: &str) -> impl Future<Output = Result<String>> + use<> {
        let body = json!({ "kind": "client", "code": code, "name": name });
        let answer = self.ask::<Value>("/api/pair".into(), body);
        async move {
            let key = answer.await?["key"].as_str().map(str::to_owned);
            key.context(t("Хост не дал ключ"))
        }
    }

    /// A terminal, a browser or an emulator. The channel closes when the link does.
    pub fn stream(&self, worker: &str) -> (UnboundedSender<Term>, UnboundedReceiver<Shown>) {
        let (say, mut said) = unbounded_channel::<Term>();
        let (show, shown) = unbounded_channel();
        let url = format!("{}/ws/terminal", self.websocket());
        let hello = json!({ "token": self.token, "worker": worker }).to_string();
        self.runtime.spawn(async move {
            let work = async {
                let connecting = tokio_tungstenite::connect_async_with_config(&url, None, true);
                let (socket, _) = timeout(SILENCE, connecting).await??;
                let (mut out, mut input) = socket.split();
                out.send(Message::text(hello)).await?;
                let mut beat = tokio::time::interval(BEAT);
                loop {
                    tokio::select! {
                        _ = beat.tick() => out.send(Message::text("null")).await?,
                        what = said.recv() => match what {
                            Some(what) => out.send(Message::text(serde_json::to_string(&what)?)).await?,
                            None => return anyhow::Ok(()),
                        },
                        message = timeout(SILENCE, input.next()) => {
                            let Some(Ok(message)) = message? else { return Ok(()) };
                            let Message::Text(text) = message else { continue };
                            if let Ok(what) = serde_json::from_str(&text)
                                && show.send(what).is_err()
                            {
                                return Ok(());
                            }
                        }
                    }
                }
            };
            if let Err(error) = work.await {
                log::info!("no stream from the host: {error:#}");
            }
        });
        (say, shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_questions_are_asked_again() {
        let session = |what| Query::Of {
            session: "s".into(),
            dir: None,
            what,
        };
        assert!(asks_only(&json!(session(Of::Pull))));
        assert!(asks_only(&json!(Query::Trees)));
        assert!(asks_only(&json!("keys")));
        assert!(!asks_only(&json!(session(Of::Push))));
        assert!(!asks_only(&json!(Query::Rules(Some(Default::default())))));
        assert!(!asks_only(&json!({ "revoke": "k" })));
    }
}
