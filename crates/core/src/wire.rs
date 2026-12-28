//! A connection to an ACP agent. The protocol is the work of the official SDK; this puts all
//! that arrives into one queue, in the order the agent sent it. The final answer of a turn can
//! therefore not overtake the updates before it.

use crate::process::{Launch, LineProcess};
use agent_client_protocol::v1::{ConnectionTo, Responder};
use agent_client_protocol::{
    Agent, Client, Dispatch, Error, Handled, JsonRpcMessage, JsonRpcNotification, Lines,
    UntypedMessage, V1, is_connection_terminated, is_incoming_transport_closed,
};
use anyhow::{Context as _, Result, anyhow, bail};
use serde_json::Value;
use std::collections::VecDeque;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

/// What the agent sends is left as JSON, because many agents add things of their own that the
/// types of the SDK refuse.
pub enum Message {
    Notification {
        method: String,
        params: Value,
    },
    Request {
        method: String,
        params: Value,
        reply: Box<Responder>,
    },
    Response {
        id: u64,
        result: Result<Value, String>,
    },
}

pub struct Wire {
    pub process: LineProcess,
    agent: ConnectionTo<Agent>,
    messages: mpsc::UnboundedReceiver<Message>,
    /// Does not keep the queue open once the connection has ended.
    queue: mpsc::WeakUnboundedSender<Message>,
    buffered: VecDeque<Message>,
    next_id: u64,
    /// Ends the connection when dropped.
    stop: oneshot::Sender<()>,
}

impl Wire {
    pub async fn open(launch: &Launch) -> Result<Self> {
        let mut process = LineProcess::spawn(launch)?;
        let (stdin, stdout) = process.pipes().context("the agent has no pipes")?;
        type Input = mpsc::UnboundedSender<String>;
        let outgoing = futures::sink::unfold(stdin, |stdin: Input, line: String| async move {
            let sent = stdin.send(line + "\n");
            sent.map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
            Ok::<_, std::io::Error>(stdin)
        });
        let incoming = futures::stream::unfold(stdout, |mut stdout| async move {
            let value: Value = stdout.recv().await?;
            Some((Ok(value.to_string()), stdout))
        });
        let (all, messages) = mpsc::unbounded_channel();
        let queue = all.downgrade();
        let (stop, stopped) = oneshot::channel::<()>();
        let (ready, agent) = oneshot::channel();
        tokio::spawn(async move {
            let ended = Client
                .v1()
                .name("debil")
                .on_receive_dispatch(
                    async move |message: Dispatch<UntypedMessage, UntypedMessage, V1>, _| {
                        let message = match message {
                            Dispatch::Request(message, reply) => {
                                let (method, params) = message.into_parts();
                                Message::Request {
                                    method,
                                    params,
                                    reply: Box::new(reply),
                                }
                            }
                            Dispatch::Notification(message) => {
                                let (method, params) = message.into_parts();
                                Message::Notification { method, params }
                            }
                            message => {
                                return Ok(Handled::No {
                                    message,
                                    retry: false,
                                });
                            }
                        };
                        let _ = all.send(message);
                        Ok(Handled::Yes)
                    },
                    agent_client_protocol::on_receive_dispatch!(),
                )
                .connect_with(Lines::new(outgoing, incoming), async move |agent| {
                    let _ = ready.send(agent.clone());
                    tokio::select! {
                        () = agent.incoming_closed() => {}
                        _ = stopped => {}
                    }
                    Ok(())
                })
                .await;
            if let Err(error) = ended {
                log::warn!("ACP connection: {error}");
            }
        });
        Ok(Self {
            process,
            agent: agent.await.context("the connection ended at once")?,
            messages,
            queue,
            buffered: VecDeque::new(),
            next_id: 0,
            stop,
        })
    }

    /// The result comes as a `Message::Response` with the number this returns.
    pub fn request(&mut self, message: impl JsonRpcMessage) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        let queue = self.queue.clone();
        let sent = message.to_untyped_message().and_then(|message| {
            let sent = self.agent.prepare_request(message);
            sent.on_receiving_result(async move |result: Result<Value, Error>| {
                let result = match result {
                    // The end of the process says more than that.
                    Err(e) if is_incoming_transport_closed(&e) || is_connection_terminated(&e) => {
                        return Ok(());
                    }
                    result => result.map_err(|e| text(&e)),
                };
                if let Some(queue) = queue.upgrade() {
                    let _ = queue.send(Message::Response { id, result });
                }
                Ok(())
            })
        });
        if let Err(error) = sent {
            log::warn!("not sent to the agent: {error}");
        }
        id
    }

    pub fn notify(&self, message: impl JsonRpcNotification) {
        if let Err(error) = self.agent.send_notification(message) {
            log::warn!("not sent to the agent: {error}");
        }
    }

    /// Next message in the order of arrival. Cancel-safe.
    pub async fn next(&mut self) -> Option<Message> {
        match self.buffered.pop_front() {
            Some(message) => Some(message),
            None => self.messages.recv().await,
        }
    }

    /// Next message that is new. Cancel-safe.
    pub async fn receive(&mut self) -> Option<Message> {
        self.messages.recv().await
    }

    /// Leaves a message for `next`.
    pub fn keep(&mut self, message: Message) {
        self.buffered.push_back(message);
    }

    pub fn take_buffered(&mut self) -> Option<Message> {
        self.buffered.pop_front()
    }

    /// Sends a request and waits for its response, keeping everything else for `next`.
    pub async fn call(&mut self, message: impl JsonRpcMessage, timeout: Duration) -> Result<Value> {
        let method = message.method().to_owned();
        let wanted = self.request(message);
        let wait = async {
            while let Some(message) = self.messages.recv().await {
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

    pub async fn stop(self) {
        drop(self.stop);
        self.process.stop().await;
    }
}

/// What an error says when the person has to sign in first.
pub const AUTH_REQUIRED: &str = "authentication required";

fn text(error: &Error) -> String {
    let text = match serde_json::to_value(error) {
        Ok(error) => crate::rpc::error_text(&error),
        Err(_) => error.to_string(),
    };
    // Not every agent says it in these words.
    let sign_in = error.code == Error::auth_required().code;
    if sign_in && !text.to_lowercase().contains(AUTH_REQUIRED) {
        return format!("{AUTH_REQUIRED}: {text}");
    }
    text
}
