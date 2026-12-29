use super::api::{answer, bearer};
use super::{Hub, Shared};
use crate::look::{Of, file_name, read};
use crate::wire::Kind;
use anyhow::{Context as _, Result, ensure};
use axum::body::Body;
use axum::extract::{Path as Segment, State as Host};
use axum::http::{HeaderMap, Method};
use axum::response::Response;
use futures_util::StreamExt as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cmp::Reverse;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::UNIX_EPOCH;
use tokio::io::AsyncWriteExt as _;
use tokio::task::block_in_place;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Artifact {
    pub name: String,
    /// Another one for each version, so that a download never mixes two.
    pub path: PathBuf,
    pub size: u64,
    pub time: u64,
}

pub struct Artifacts {
    dir: PathBuf,
    one: Mutex<()>,
}

struct Part(PathBuf);

impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn unique() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

impl Artifacts {
    pub fn new(data: &Path) -> Self {
        let dir = data.join("artifacts");
        let _ = std::fs::remove_dir_all(dir.join(".part"));
        let one = Mutex::default();
        Self { dir, one }
    }

    fn one(&self) -> MutexGuard<'_, ()> {
        self.one.lock().expect("nothing panics while it has this")
    }

    fn folder(&self, session: &str) -> Result<PathBuf> {
        ensure!(!session.starts_with('.'), "This is not a session.");
        Ok(self.dir.join(file_name(session)?))
    }

    fn part(&self, name: &str) -> Result<(Part, PathBuf)> {
        let part = Part(self.dir.join(".part").join(unique()));
        let file = part.0.join(file_name(name)?);
        std::fs::create_dir_all(&part.0)?;
        Ok((part, file))
    }

    fn settle(
        &self,
        session: &str,
        name: &str,
        part: &Part,
        known: impl Fn() -> bool,
    ) -> Result<()> {
        let _one = self.one();
        ensure!(known(), "The session was deleted.");
        let (old, folder) = (self.list(session)?, self.folder(session)?);
        std::fs::create_dir_all(&folder)?;
        std::fs::rename(&part.0, folder.join(unique()))?;
        let mut old = old.iter().filter(|old| old.name == name);
        old.try_for_each(|old| self.remove(old))
    }

    fn remove(&self, artifact: &Artifact) -> Result<()> {
        let version = artifact.path.parent().context("It is in a folder.")?;
        Ok(std::fs::remove_dir_all(version)?)
    }

    pub fn list(&self, session: &str) -> Result<Vec<Artifact>> {
        let versions = match std::fs::read_dir(self.folder(session)?) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(vec![]),
            versions => versions?,
        };
        let artifact = |version: std::fs::DirEntry| {
            let file = std::fs::read_dir(version.path()).ok()?.flatten().next()?;
            let about = file.metadata().ok()?;
            let time = about.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some(Artifact {
                name: file.file_name().into_string().ok()?,
                path: file.path(),
                size: about.len(),
                time: time.as_secs(),
            })
        };
        let mut all: Vec<_> = versions.flatten().filter_map(artifact).collect();
        all.sort_by(|a, b| (Reverse(a.time), &a.name).cmp(&(Reverse(b.time), &b.name)));
        Ok(all)
    }

    fn delete(&self, session: &str, name: &str) -> Result<()> {
        let _one = self.one();
        let all = self.list(session)?;
        let found: Vec<_> = all.iter().filter(|old| old.name == name).collect();
        ensure!(!found.is_empty(), "There is no artifact {name}.");
        found.into_iter().try_for_each(|old| self.remove(old))
    }

    pub fn forget(&self, session: &str) {
        let _one = self.one();
        let gone = self.folder(session).map(std::fs::remove_dir_all);
        match gone {
            Ok(Err(error)) if error.kind() != ErrorKind::NotFound => {
                log::error!("the artifacts of a deleted session are still here: {error}");
            }
            _ => {}
        }
    }

    pub fn copy(&self, from: &str, to: &str) -> Result<()> {
        for artifact in self.list(from)? {
            let folder = self.folder(to)?.join(unique());
            std::fs::create_dir_all(&folder)?;
            std::fs::hard_link(&artifact.path, folder.join(&artifact.name))?;
        }
        Ok(())
    }

    /// Nothing if this is not about an artifact.
    pub fn look(&self, session: &str, what: &Of) -> Option<Result<Value>> {
        let (path, from) = match what {
            Of::Size(path) => (path, None),
            Of::Read { path, from } => (path, Some(*from)),
            _ => return None,
        };
        path.starts_with(&self.dir).then(|| {
            let all = self.list(session)?;
            let found = all.iter().find(|artifact| artifact.path == *path);
            let found = found.context("The agent has replaced or deleted this file.")?;
            match from {
                Some(from) => read(&found.path, from),
                None => Ok(json!({ "path": found.path, "size": found.size })),
            }
        })
    }
}

impl Hub {
    async fn hand(
        &self,
        headers: &HeaderMap,
        (session, name): (&str, &str),
        method: Method,
        body: Body,
    ) -> Result<Value> {
        let known = || self.state().sessions.get(session).map(|s| s.worker.clone());
        // A worker may only speak for its own sessions. The key of the host itself has no name.
        let key = bearer(headers).and_then(|key| self.enter(key, Kind::Worker));
        let own = |worker: &String| {
            key.as_ref()
                .is_some_and(|key| key.id.is_empty() || key.name == *worker)
        };
        ensure!(
            known().as_ref().is_some_and(own),
            "The host does not know this session."
        );
        let all = &self.artifacts;
        match method {
            Method::PUT => {
                let (part, path) = all.part(name)?;
                let mut file = tokio::fs::File::create(&path).await?;
                let mut data = body.into_data_stream();
                while let Some(piece) = data.next().await {
                    file.write_all(&piece?).await?;
                }
                file.flush().await?;
                block_in_place(|| all.settle(session, name, &part, || known().is_some()))?;
                Ok(Value::Null)
            }
            Method::DELETE => Ok(json!(block_in_place(|| all.delete(session, name))?)),
            _ => Ok(json!(block_in_place(|| all.list(session))?)),
        }
    }
}

pub(super) async fn hand(
    Host(hub): Host<Shared>,
    Segment(place): Segment<Vec<String>>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let text = |at: usize| place.get(at).map_or("", |text| text);
    let done = hub.hand(&headers, (text(0), text(1)), method, body).await;
    answer(done.map_err(|error| format!("{error:#}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(all: &Artifacts, name: &str, text: &str) -> Result<Artifact> {
        let (part, path) = all.part(name)?;
        std::fs::write(&path, text)?;
        all.settle("s", name, &part, || true)?;
        let found = all.list("s")?.into_iter().find(|a| a.name == name);
        Ok(found.unwrap())
    }

    #[test]
    fn a_new_version_takes_the_place_of_the_old_one() {
        let root = tempfile::tempdir().unwrap();
        let all = Artifacts::new(root.path());
        assert!(all.list("s").unwrap().is_empty());
        let old = put(&all, "app.apk", "one").unwrap();
        put(&all, "report.html", "x").unwrap();
        let new = put(&all, "app.apk", "three").unwrap();
        assert_eq!(all.list("s").unwrap().len(), 2);
        let read = |session, path: &Path| {
            let path = path.to_owned();
            all.look(session, &Of::Read { path, from: 1 }).unwrap()
        };
        assert!(read("s", &old.path).is_err() && !old.path.exists());
        assert_eq!(read("s", &new.path).unwrap()["data"], "aHJlZQ==");
        let about = all.look("s", &Of::Size(new.path.clone())).unwrap().unwrap();
        assert_eq!(about["size"], 5);
        assert!(read("other", &new.path).is_err());
        assert!(read("s", &all.dir.join("../host.db")).is_err());
        assert!(all.look("s", &Of::Size("app.apk".into())).is_none());

        all.copy("s", "moved").unwrap();
        all.delete("s", "app.apk").unwrap();
        assert!(all.delete("s", "app.apk").is_err());
        all.forget("s");
        assert!(all.list("s").unwrap().is_empty());
        assert_eq!(all.list("moved").unwrap().len(), 2);
    }

    #[test]
    fn what_does_not_arrive_changes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let all = Artifacts::new(root.path());
        let kept = put(&all, "a.txt", "kept").unwrap();
        for name in ["", "..", "../up", "a/b", "/a", "a/"] {
            assert!(all.part(name).is_err(), "{name}");
        }
        let (part, path) = all.part("a.txt").unwrap();
        std::fs::write(&path, "half").unwrap();
        all.forget(".part");
        assert!(path.exists() && all.list(".part").is_err());
        assert!(all.settle("s", "a.txt", &part, || false).is_err());
        drop(part);
        assert!(!path.exists());
        let (part, path) = all.part("a.txt").unwrap();
        std::fs::write(&path, "half").unwrap();
        std::mem::forget(part);
        let all = Artifacts::new(root.path());
        assert!(!path.exists());
        assert_eq!(all.list("s").unwrap(), [kept]);
    }
}
