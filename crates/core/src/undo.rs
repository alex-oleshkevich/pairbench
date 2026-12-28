//! Files that are about to be overwritten or deleted go to a safe place first.

use crate::git;
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long the files of an earlier Reject are kept.
const KEEP: Duration = Duration::from_secs(30 * 24 * 3600);

/// What a Reject took away. Everything about it can be taken back with `git::undo`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Undo {
    /// The folder with the files as they were. One that is not in it did not exist.
    pub place: PathBuf,
    /// Relative to the repository.
    pub paths: Vec<String>,
}

/// What came of putting files back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Put {
    pub count: usize,
    /// Why some files were left as they are.
    pub problems: Vec<String>,
    pub undo: Undo,
}

/// Moves files of a repository away, one after the other, and remembers which.
pub struct Safe {
    root: PathBuf,
    put: Put,
}

impl Safe {
    /// The place is inside `.git`, so that nothing leaves the disk or the computer.
    pub fn new(root: &Path) -> Result<Self> {
        let store = git::store(root).context("the repository was not found")?;
        let all = store.join("debil-undo");
        for old in fs::read_dir(&all).into_iter().flatten().flatten() {
            let age = old.metadata().and_then(|m| m.modified());
            if age.is_ok_and(|t| t.elapsed().is_ok_and(|age| age > KEEP)) {
                let _ = fs::remove_dir_all(old.path());
            }
        }
        let time = chrono::Local::now().format("%Y-%m-%d-%H%M%S");
        let id = uuid::Uuid::new_v4().simple().to_string();
        let place = all.join(format!("{time}-{}", &id[..6]));
        fs::create_dir_all(&place)
            .with_context(|| format!("no copy could be kept in {}", place.display()))?;
        Ok(Self {
            root: root.into(),
            put: Put {
                count: 0,
                problems: vec![],
                undo: Undo {
                    place,
                    paths: vec![],
                },
            },
        })
    }

    /// Moves a file away and lets `write` make the new one. If that fails, the old one
    /// comes back.
    pub fn replace(&mut self, path: &str, write: impl FnOnce(&Path) -> Result<()>) {
        let (full, copy) = (self.root.join(path), self.put.undo.place.join(path));
        let step = free(&self.root, path).and_then(|_| {
            let was = fs::symlink_metadata(&full).is_ok();
            if was {
                take(&full, &copy).with_context(|| format!("{path} could not be kept"))?;
            }
            write(&full).inspect_err(|_| {
                if was {
                    let _ = fs::remove_file(&full);
                    if let Err(error) = take(&copy, &full) {
                        log::error!("{} is now {}: {error}", full.display(), copy.display());
                    }
                }
            })
        });
        match step {
            Ok(()) => {
                self.put.count += 1;
                self.put.undo.paths.push(path.into());
            }
            Err(error) => self.problem(format!("{error:#}")),
        }
    }

    /// Copies a file and lets `write` change it in place.
    pub fn change(&mut self, path: &str, write: impl FnOnce() -> Result<()>) {
        let (full, copy) = (self.root.join(path), self.put.undo.place.join(path));
        let kept = copy_file(&full, &copy).with_context(|| format!("{path} could not be kept"));
        match kept.and_then(|_| write()) {
            Ok(()) => {
                self.put.count += 1;
                self.put.undo.paths.push(path.into());
            }
            Err(error) => self.problem(format!("{error:#}")),
        }
    }

    /// Moves a file away, with the folders that are empty then.
    pub fn delete(&mut self, path: &str) {
        let root = self.root.clone();
        self.replace(path, |full| {
            if let Some(above) = full.parent() {
                clear(&root, above);
            }
            Ok(())
        });
    }

    pub fn place(&self) -> PathBuf {
        self.put.undo.place.clone()
    }

    pub fn problem(&mut self, text: String) {
        self.put.problems.push(text);
    }

    pub fn done(self) -> Put {
        if self.put.undo.paths.is_empty() {
            let _ = fs::remove_dir_all(&self.put.undo.place);
        }
        self.put
    }
}

/// Copies a file or a link as it is.
pub fn copy_file(from: &Path, to: &Path) -> Result<()> {
    if let Some(above) = to.parent() {
        fs::create_dir_all(above)?;
    }
    #[cfg(unix)]
    if from.is_symlink() {
        return Ok(std::os::unix::fs::symlink(fs::read_link(from)?, to)?);
    }
    fs::copy(from, to)?;
    Ok(())
}

fn take(from: &Path, to: &Path) -> Result<()> {
    if let Some(above) = to.parent() {
        fs::create_dir_all(above)?;
    }
    if fs::rename(from, to).is_err() {
        copy_file(from, to)?;
        fs::remove_file(from)?;
    }
    Ok(())
}

/// Fails if something else than a file stands where a file goes, or where its folders go.
/// Git would replace it, with everything in it.
fn free(root: &Path, path: &str) -> Result<()> {
    let is_dir = |p: &Path| fs::symlink_metadata(p).map(|m| m.is_dir());
    let relative = Path::new(path);
    if is_dir(&root.join(relative)).unwrap_or(false) {
        bail!("{path} is a folder with other files now and was left as it is");
    }
    for above in relative.ancestors().skip(1) {
        if !above.as_os_str().is_empty() && !is_dir(&root.join(above)).unwrap_or(true) {
            let above = above.display();
            bail!("{path} was left as it is, since {above} is not a folder now");
        }
    }
    Ok(())
}

/// Removes empty folders from here up. Git knows none.
fn clear(root: &Path, dir: &Path) {
    let above = dir.ancestors().take_while(|d| *d != root);
    let _ = above.map(fs::remove_dir).take_while(Result::is_ok).count();
}

/// Copies a file or a folder with everything in it.
pub fn copy_all(from: &Path, to: &Path) -> Result<()> {
    if from.is_symlink() || !from.is_dir() {
        return copy_file(from, to);
    }
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        copy_all(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

pub fn size(path: &Path) -> u64 {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => (fs::read_dir(path).into_iter().flatten().flatten())
            .map(|entry| size(&entry.path()))
            .sum(),
        Ok(meta) => meta.len(),
        Err(_) => 0,
    }
}
