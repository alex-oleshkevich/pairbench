// Messages are short-lived, and boxes would only be in the way.
#![allow(clippy::large_enum_variant)]

pub mod client;
pub mod db;
pub mod feed;
pub mod flows;
pub mod host;
pub mod look;
pub mod moving;
pub mod push;
pub mod screen;
pub mod sources;
pub mod terminal;
pub mod tidy;
pub mod tools;
pub mod tunnel;
pub mod vault;
pub mod watch;
pub mod wire;
pub mod worker;

pub async fn stopped() {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("signals can be heard");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
}
