use crate::feed::Place;
use crate::wire::{BEAT, FromClient, LARGEST, Pieces, SILENCE, ToClient, What};
use anyhow::{Context as _, Result};
use futures_util::{SinkExt as _, StreamExt as _};
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::tungstenite::{Message, protocol::WebSocketConfig};

const LONGEST_PAUSE: Duration = Duration::from_secs(10);

pub enum Wish {
    Watch(Vec<String>),
    Do {
        id: String,
        worker: String,
        what: What,
    },
}

pub enum Heard {
    Online(bool),
    Message(ToClient),
}

struct Open {
    id: String,
    worker: String,
    what: What,
}

#[derive(Default)]
struct Memory {
    watched: Vec<String>,
    places: HashMap<String, Place>,
    open: Vec<Open>,
}

pub fn connect(host: &str, token: String) -> (UnboundedSender<Wish>, UnboundedReceiver<Heard>) {
    let url = format!("{}/ws/client", host.trim_end_matches('/'));
    let ((wishes, mut wished), (say, heard)) = (unbounded_channel(), unbounded_channel());
    let work = async move {
        let mut memory = Memory::default();
        let mut pause = Duration::from_millis(250);
        while !say.is_closed() {
            let linked = link(&url, &token, &mut memory, &mut wished, &say).await;
            let _ = say.send(Heard::Online(false));
            match linked {
                Ok(()) => pause = Duration::from_millis(250),
                Err(error) => log::info!("no link to the host: {error:#}"),
            }
            sleep(pause).await;
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
    };
    std::thread::Builder::new()
        .name("host".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            runtime.expect("tokio runtime").block_on(work);
        })
        .expect("a thread");
    (wishes, heard)
}

pub(crate) fn large() -> WebSocketConfig {
    let config = WebSocketConfig::default();
    config
        .max_message_size(Some(LARGEST))
        .max_frame_size(Some(LARGEST))
}

async fn link(
    url: &str,
    token: &str,
    memory: &mut Memory,
    wished: &mut UnboundedReceiver<Wish>,
    say: &UnboundedSender<Heard>,
) -> Result<()> {
    let connecting = tokio_tungstenite::connect_async_with_config(url, Some(large()), true);
    let (socket, _) = timeout(SILENCE, connecting).await??;
    let (mut out, mut input) = socket.split();
    let line =
        |message: &FromClient| Message::text(serde_json::to_string(message).expect("plain data"));
    let watch = |memory: &Memory| {
        let place = |id: &String| {
            (
                id.clone(),
                memory.places.get(id).cloned().unwrap_or_default(),
            )
        };
        line(&FromClient::Watch(
            memory.watched.iter().map(place).collect(),
        ))
    };
    let command = |open: &Open| {
        let Open { id, worker, what } = open;
        line(&FromClient::Command {
            id: id.clone(),
            worker: worker.clone(),
            what: what.clone(),
        })
    };
    out.send(line(&FromClient::Hello {
        token: token.into(),
    }))
    .await?;
    out.send(watch(memory)).await?;
    for open in &memory.open {
        out.send(command(open)).await?;
    }
    let mut beat = tokio::time::interval(BEAT);
    let mut pieces = Pieces::default();
    let _ = say.send(Heard::Online(true));
    loop {
        let sent = tokio::select! {
            _ = beat.tick() => out.send(line(&FromClient::Beat)).await,
            wish = wished.recv() => match wish.context("nobody wants anything any more")? {
                Wish::Watch(sessions) => {
                    memory.watched = sessions;
                    out.send(watch(memory)).await
                }
                Wish::Do { id, worker, what } => {
                    let open = Open { id, worker, what };
                    let sent = out.send(command(&open)).await;
                    memory.open.push(open);
                    sent
                }
            },
            message = timeout(SILENCE, input.next()) => {
                let Ok(Some(Ok(message))) = message else { return Ok(()) };
                let message = match &message {
                    Message::Text(text) => serde_json::from_str(text),
                    Message::Binary(piece) => match pieces.add(piece) {
                        Some(text) => text.map_err(serde_json::Error::io).and_then(|text| serde_json::from_str(&text)),
                        None => continue,
                    },
                    _ => continue,
                };
                let message = match message {
                    Ok(message) => message,
                    Err(error) => {
                        log::warn!("a message was not understood: {error}");
                        continue;
                    }
                };
                match &message {
                    ToClient::Accepted(id) => memory.open.retain(|open| open.id != *id),
                    ToClient::Done { id, .. } => memory.open.retain(|open| open.id != *id),
                    ToClient::Step(step) => {
                        let place = memory.places.entry(step.update.session.clone()).or_default();
                        if step.is_old(place) {
                            continue;
                        }
                        if !step.fits(place) {
                            if out.send(watch(memory)).await.is_err() {
                                return Ok(());
                            }
                            continue;
                        }
                        *place = step.end();
                    }
                    _ => {}
                }
                let _ = say.send(Heard::Message(message));
                Ok(())
            }
        };
        if sent.is_err() {
            return Ok(());
        }
    }
}
