//! The developer tools of the browser itself, as a page beside the one they are for. They want
//! a socket to talk through; what they get is a stand-in that hands everything to us, so no
//! port is open to other programs.

use super::{Connection, Hub, Tab};
use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

const PAGE: &str = "devtools://devtools/bundled/devtools_app.html?ws=debil/page";

/// Stands in for the socket. `debilTools` leads to us, and we call `debilTold`.
const SOCKET: &str = r#"(() => {
  let open;
  window.WebSocket = class extends EventTarget {
    constructor(url) {
      super();
      this.url = url;
      this.readyState = 0;
      open = this;
      setTimeout(() => { this.readyState = 1; this.tell(new Event('open')); });
    }
    tell(event) { this['on' + event.type]?.(event); this.dispatchEvent(event); }
    send(text) { debilTools(text); }
    close() { this.readyState = 3; this.tell(new CloseEvent('close')); }
  };
  window.debilTold = data => open?.tell(new MessageEvent('message', { data }));
})()"#;

/// Tools that are open for a page.
pub(super) struct Link {
    /// The page they are for.
    page: String,
    /// Where the page of the tools is reached.
    front: String,
    /// The channel to the page that only the tools use.
    channel: String,
    /// The same for frames and workers of the page.
    inner: HashSet<String>,
    /// The tools have asked for something, so they are there.
    ready: bool,
}

/// A question of the tools that the browser has yet to answer.
pub(super) struct Relay {
    front: String,
    id: Value,
    inner: Option<String>,
}

impl Relay {
    pub(super) fn answer(self, connection: &Connection, mut message: Value) {
        message["id"] = self.id;
        if let Some(fields) = message.as_object_mut() {
            fields.remove("sessionId");
        }
        if let Some(inner) = self.inner {
            message["sessionId"] = json!(inner);
        }
        tell(connection, &self.front, &message);
    }
}

fn tell(connection: &Connection, front: &str, message: &Value) {
    let text = json!(message.to_string());
    let params = json!({ "expression": format!("debilTold({text})") });
    // Without them there is nobody to tell.
    let _ = connection.send(front, "Runtime.evaluate", params);
}

impl Hub {
    /// Opens the tools for a page, or finds those that are open. With a place they show the
    /// element that is there. Returns the id of their own tab.
    pub async fn open_tools(
        self: &Arc<Self>,
        page: &str,
        place: Option<(f64, f64)>,
        dark: bool,
    ) -> Result<String> {
        let (connection, channel) = self.channel(page)?;
        // The node keeps its number, whatever the tools do.
        let node = match place {
            Some((x, y)) => {
                let _ = self.call(page, "DOM.enable", json!({})).await;
                let at = json!({ "x": x as i64, "y": y as i64 });
                let found = connection.call(&channel, "DOM.getNodeForLocation", at).await;
                found.ok().and_then(|n| n["backendNodeId"].as_i64())
            }
            None => None,
        };
        let known = (self.state().tools.iter())
            .find(|(_, link)| link.page == page)
            .map(|(id, _)| id.clone());
        let id = match known {
            Some(id) => id,
            None => self.start_tools(&connection, page, dark).await?,
        };
        if let Some(node) = node {
            self.point_at(&connection, &id, node).await;
        }
        Ok(id)
    }

    async fn start_tools(
        self: &Arc<Self>,
        connection: &Arc<Connection>,
        page: &str,
        dark: bool,
    ) -> Result<String> {
        let session = self.tab(page).context("the browser tab is closed")?.session;
        let blank = json!({
            "url": "about:blank", "newWindow": true, "width": 1280, "height": 800
        });
        let created = connection.call("", "Target.createTarget", blank).await?;
        let id = created["targetId"].as_str().context("no tab came back")?;
        self.adopt(connection, id.into(), &session, None).await?;
        self.update(id, |tab| tab.inspects = Some(page.into()));
        let result = self.connect_tools(connection, id, page, dark).await;
        if result.is_err() {
            let _ = self.close(id).await;
        }
        result.context("the developer tools did not open")?;
        Ok(id.into())
    }

    async fn connect_tools(
        &self,
        connection: &Connection,
        id: &str,
        page: &str,
        dark: bool,
    ) -> Result<()> {
        let own = json!({ "targetId": page, "flatten": true });
        let own = connection.call("", "Target.attachToTarget", own).await?;
        let channel = own["sessionId"].as_str().context("no way to the page")?;
        let (_, front) = self.channel(id)?;
        let link = Link {
            page: page.into(),
            front: front.clone(),
            channel: channel.into(),
            inner: HashSet::new(),
            ready: false,
        };
        self.state().tools.insert(id.into(), link);
        let look = json!({ "name": "prefers-color-scheme", "value": if dark { "dark" } else { "light" } });
        for (method, params) in [
            ("Runtime.addBinding", json!({ "name": "debilTools" })),
            (
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": SOCKET }),
            ),
            ("Emulation.setEmulatedMedia", json!({ "features": [look] })),
            ("Page.navigate", json!({ "url": PAGE })),
        ] {
            let done = connection.call(&front, method, params).await?;
            if let Some(error) = done["errorText"].as_str() {
                anyhow::bail!("{error}");
            }
        }
        Ok(())
    }

    /// Has the tools show an element, once they are there.
    async fn point_at(&self, connection: &Connection, id: &str, node: i64) {
        for _ in 0..100 {
            let (ready, front) = match self.state().tools.get(id) {
                Some(link) => (link.ready, link.front.clone()),
                None => return,
            };
            if ready {
                let event = json!({
                    "method": "Overlay.inspectNodeRequested", "params": { "backendNodeId": node }
                });
                // They ask for a lot first, and are deaf to this until they have the answers.
                tokio::time::sleep(Duration::from_millis(700)).await;
                return tell(connection, &front, &event);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Takes what is said by the tools or for them. False if the event is for us.
    pub(super) fn relay(&self, connection: &Connection, channel: &str, message: &Value) -> bool {
        let params = &message["params"];
        let mut state = self.state();
        if message["method"] == "Runtime.bindingCalled" && params["name"] == "debilTools" {
            let link = state.tools.values_mut().find(|l| l.front == channel);
            let asked = params["payload"].as_str().unwrap_or_default();
            let (Some(link), Ok(asked)) = (link, serde_json::from_str::<Value>(asked)) else {
                return true;
            };
            link.ready = true;
            let inner = asked["sessionId"].as_str().map(String::from);
            // Another page is none of their business.
            if inner.as_ref().is_some_and(|inner| !link.inner.contains(inner)) {
                return true;
            }
            let (front, own) = (link.front.clone(), link.channel.clone());
            drop(state);
            let id = connection.number();
            let relay = Relay {
                front,
                id: asked["id"].clone(),
                inner: inner.clone(),
            };
            connection.relays.lock().unwrap().insert(id, relay);
            let method = asked["method"].as_str().unwrap_or_default();
            let given = match asked.get("params") {
                Some(given) => given.clone(),
                None => json!({}),
            };
            let _ = connection.write(id, &inner.unwrap_or(own), method, given);
            return true;
        }
        if channel.is_empty() {
            return false;
        }
        let of = |link: &&mut Link| link.channel == channel || link.inner.contains(channel);
        let Some(link) = state.tools.values_mut().find(of) else {
            return false;
        };
        if let Some(inner) = params["sessionId"].as_str() {
            match message["method"].as_str() {
                Some("Target.attachedToTarget") => {
                    link.inner.insert(inner.into());
                }
                Some("Target.detachedFromTarget") => {
                    link.inner.remove(inner);
                }
                _ => {}
            }
        }
        let front = link.front.clone();
        let mut message = message.clone();
        if link.channel == channel
            && let Some(fields) = message.as_object_mut()
        {
            fields.remove("sessionId");
        }
        drop(state);
        tell(connection, &front, &message);
        true
    }

    /// The tabs of tools that make no sense without this one.
    pub(super) fn tools_of(&self, page: &str) -> Vec<String> {
        let state = self.state();
        let own = state.tools.iter().filter(|(_, link)| link.page == page);
        own.map(|(id, _)| id.clone()).collect()
    }

    /// Lets go of the page that a closed tab had the tools for.
    pub(super) fn end_tools(&self, connection: &Connection, id: &str) {
        if let Some(link) = self.state().tools.remove(id) {
            let own = json!({ "sessionId": link.channel });
            let _ = connection.send("", "Target.detachFromTarget", own);
        }
    }
}

impl Tab {
    /// Whether it shows the tools for another tab, which are only for the person.
    pub fn is_tools(&self) -> bool {
        self.inspects.is_some()
    }
}
