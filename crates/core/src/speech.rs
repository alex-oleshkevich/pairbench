//! The model that turns speech into text on this computer. It is large, so it comes only when somebody asks for it.

use crate::config::data_dir;
use anyhow::{Context as _, Result, bail, ensure};
use futures::StreamExt as _;
use sha2::{Digest as _, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::AsyncWriteExt as _;

const SOURCE: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";

/// A Whisper model in the format of whisper.cpp.
#[derive(Debug, PartialEq)]
pub struct SpeechModel {
    pub name: &'static str,
    pub file: &'static str,
    pub size: u64,
    sha256: &'static str,
}

pub const FAST: SpeechModel = SpeechModel {
    name: "Whisper small",
    file: "ggml-small-q5_1.bin",
    size: 190_085_487,
    sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
};

pub const EXACT: SpeechModel = SpeechModel {
    name: "Whisper large v3 turbo",
    file: "ggml-large-v3-turbo-q5_0.bin",
    size: 574_041_195,
    sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
};

impl SpeechModel {
    pub fn megabytes(&self) -> u64 {
        self.size / 1_000_000
    }

    pub fn path(&self) -> PathBuf {
        folder().join(self.file)
    }
}

fn folder() -> PathBuf {
    data_dir().join("speech")
}

/// The model that is here. A file gets its name only once it is complete.
pub fn installed() -> Option<&'static SpeechModel> {
    [&EXACT, &FAST].into_iter().find(|m| m.path().is_file())
}

pub fn remove() -> Result<()> {
    for model in [&EXACT, &FAST] {
        match std::fs::remove_file(model.path()) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error).context("The speech model could not be removed");
            }
            _ => {}
        }
    }
    Ok(())
}

/// `progress` hears how many bytes are here. Takes the place of the other model.
pub async fn download(model: &SpeechModel, progress: impl FnMut(u64)) -> Result<()> {
    let from = format!("{SOURCE}/{}", model.file);
    fetch(&from, model, &folder(), progress).await?;
    for other in [&EXACT, &FAST] {
        if other != model {
            let _ = std::fs::remove_file(other.path());
        }
    }
    Ok(())
}

async fn fetch(
    from: &str,
    model: &SpeechModel,
    folder: &Path,
    mut progress: impl FnMut(u64),
) -> Result<()> {
    std::fs::create_dir_all(folder)?;
    // Goes away with everything that ends this early, also when nobody waits for it any more.
    let part = Part(folder.join(format!("{}.part", model.file)));
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .build()?;
    let answer = client.get(from).send().await?.error_for_status()?;
    let mut stream = answer.bytes_stream();
    let mut file = tokio::fs::File::create(&part.0).await?;
    let (mut hash, mut done) = (Sha256::new(), 0);
    while let Some(bytes) = stream.next().await {
        let bytes = bytes.context("The download broke off")?;
        done += bytes.len() as u64;
        ensure!(done <= model.size, "The file is larger than it should be");
        hash.update(&bytes);
        file.write_all(&bytes).await?;
        progress(done);
    }
    file.flush().await?;
    drop(file);
    let hash: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if hash != model.sha256 {
        bail!("The downloaded speech model is damaged. Try again.");
    }
    std::fs::rename(&part.0, folder.join(model.file))?;
    Ok(())
}

struct Part(PathBuf);

impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt as _;

    /// Answers one request with this text.
    async fn serve(body: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/model", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = stream.read(&mut [0; 4096]).await;
            let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n", body.len());
            let _ = stream.write_all((head + body).as_bytes()).await;
        });
        address
    }

    #[tokio::test]
    async fn only_a_complete_and_correct_model_gets_its_name() {
        let model = SpeechModel {
            name: "",
            file: "model.bin",
            size: 5,
            sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
        };
        let dir = tempfile::tempdir().unwrap();
        let mut seen = 0;
        let good = serve("hello").await;
        fetch(&good, &model, dir.path(), |n| seen = n)
            .await
            .unwrap();
        assert_eq!(seen, 5);
        assert!(dir.path().join("model.bin").is_file());

        for wrong in ["jello", "hello world", ""] {
            let dir = tempfile::tempdir().unwrap();
            let from = serve(wrong).await;
            assert!(fetch(&from, &model, dir.path(), |_| {}).await.is_err());
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }
}
