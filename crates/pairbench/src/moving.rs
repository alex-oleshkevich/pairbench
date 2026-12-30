use crate::look::{PART, run};
use crate::tidy;
use crate::worker::Desk;
use anyhow::{Context as _, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use debil_core::event::{Item, Usage};
use debil_core::session::Past;
use debil_core::store::{SessionMeta, write_json};
use debil_core::{customize, git};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Move {
    Pack(String),
    Read {
        file: PathBuf,
        from: u64,
    },
    Write {
        name: String,
        from: u64,
        data: String,
    },
    Unpack {
        name: String,
    },
    Drop(String),
}

#[derive(Serialize, Deserialize)]
struct Packed {
    meta: SessionMeta,
    items: Vec<Item>,
    remote: Option<String>,
    branch: String,
    commit: String,
    /// The commit that holds what was not committed yet.
    loose: Option<String>,
}

fn remote(dir: &Path) -> Option<String> {
    let name = git::remotes(dir).into_iter().next()?;
    let url = git::remote_url(dir, &name)?;
    // The same place can be written as https or ssh.
    let url = url.trim_end_matches('/').trim_end_matches(".git");
    let url = url.split_once("://").map_or(url, |(_, rest)| rest);
    let url = url.split_once('@').map_or(url, |(_, rest)| rest);
    Some(url.replacen(':', "/", 1).to_lowercase())
}

fn folder(desk: &Desk) -> PathBuf {
    desk.data().join("moves")
}

fn own_file(desk: &Desk, name: &str) -> Result<PathBuf> {
    let good = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '.';
    ensure!(
        !name.is_empty() && name.chars().all(good) && !name.starts_with('.'),
        "This is not the name of a file."
    );
    Ok(folder(desk).join(name))
}

fn pack(dir: &Path, out: &Path, meta: SessionMeta, items: Vec<Item>) -> Result<Vec<PathBuf>> {
    let id = meta.id.clone();
    let commit = run(dir, &["rev-parse", "HEAD"])?.trim().to_owned();
    // Everything that Git would see, without a commit on the branch.
    let tree = git::snapshot(dir, &id)?;
    let clean = run(dir, &["rev-parse", "HEAD^{tree}"])?.trim() == tree;
    let loose = if clean {
        None
    } else {
        let args = [
            "commit-tree",
            &tree,
            "-p",
            &commit,
            "-m",
            "Not committed yet",
        ];
        Some(run(dir, &args)?.trim().to_owned())
    };
    let reference = format!("refs/pairbench/move/{id}");
    run(
        dir,
        &["update-ref", &reference, loose.as_ref().unwrap_or(&commit)],
    )?;
    std::fs::create_dir_all(out)?;
    let bundle = out.join(format!("{id}.bundle"));
    let path = bundle.display().to_string();
    let made = run(
        dir,
        &[
            "bundle",
            "create",
            "-q",
            &path,
            &reference,
            "--not",
            "--remotes",
        ],
    );
    // There is nothing in it if the other side can get every commit by itself.
    let empty = made
        .as_ref()
        .is_err_and(|error| error.to_string().contains("empty bundle"));
    if !empty {
        made?;
    }
    run(dir, &["update-ref", "-d", &reference])?;
    let packed = Packed {
        remote: remote(dir),
        branch: git::branch(dir).unwrap_or_default(),
        meta,
        items,
        commit,
        loose,
    };
    let about = out.join(format!("{id}.json"));
    write_json(&about, &packed)?;
    let bundle = (!empty).then_some(bundle);
    Ok(std::iter::once(about).chain(bundle).collect())
}

fn unpack(
    files: &Path,
    name: &str,
    projects: &[PathBuf],
    trees: &Path,
) -> Result<(SessionMeta, Vec<Item>)> {
    let text = std::fs::read(files.join(format!("{name}.json")))?;
    let packed: Packed = serde_json::from_slice(&text)?;
    let place = packed.remote.as_deref().context(
        "This repository has no remote, so the other worker cannot tell it is the same.",
    )?;
    let same = |dir: &&PathBuf| remote(dir).as_deref() == Some(place);
    let project = projects
        .iter()
        .find(same)
        .with_context(|| format!("There is no project of {place} on this worker. Add it first."))?;
    let bundle = files.join(format!("{name}.bundle"));
    if bundle.exists() {
        let known = run(
            project,
            &["bundle", "verify", "-q", &bundle.display().to_string()],
        );
        if known.is_err() {
            run(project, &["fetch", "-q", "--all"])?;
        }
        let from = bundle.display().to_string();
        let reference = format!("refs/pairbench/move/{name}");
        run(
            project,
            &["fetch", "-q", &from, &format!("+{reference}:{reference}")],
        )?;
    } else if run(project, &["cat-file", "-e", &packed.commit]).is_err() {
        run(project, &["fetch", "-q", "--all"])?;
    }
    let tree = git::create_worktree(
        project,
        trees,
        &format!("moved-{}", &name[..8.min(name.len())]),
    )?;
    let mut branch = tree.branch.clone().unwrap_or_default();
    if !packed.branch.is_empty() {
        let more = (2..10).map(|at| format!("{}-{at}", packed.branch));
        let free = std::iter::once(packed.branch.clone())
            .chain(more)
            .find(|name| run(project, &["branch", "-m", &branch, name]).is_ok());
        branch = free.unwrap_or(branch);
    }
    run(&tree.path, &["reset", "-q", "--hard", &packed.commit])?;
    if let Some(loose) = &packed.loose {
        run(&tree.path, &["read-tree", "-u", "--reset", loose])?;
        run(&tree.path, &["reset", "-q"])?;
    }
    let old = packed.meta;
    let base = old
        .base
        .filter(|base| run(project, &["cat-file", "-e", base]).is_ok());
    let used = Past {
        before: old.usage,
        ..Past::default()
    };
    let meta = SessionMeta {
        id: uuid::Uuid::new_v4().to_string(),
        title: old.title,
        renamed: old.renamed,
        agent: old.agent.clone(),
        cwd: tree.path.clone(),
        head: old.head.or(Some(packed.commit.clone())),
        base: base.or(Some(packed.commit)),
        worktree: Some(debil_core::store::WorktreeInfo {
            path: tree.path,
            branch: Some(branch),
            origin: project.clone(),
        }),
        model: old.model,
        mode: old.mode,
        tuning: old.tuning,
        limit: old.limit,
        usage: Usage {
            context: 0,
            window: 0,
            ..old.usage
        },
        past: [(old.agent.clone(), used)].into(),
        // The agent here does not know the conversation, so it is told.
        handoff: Some(0),
        ..SessionMeta::default()
    };
    Ok((meta, packed.items))
}

impl Desk {
    pub fn moving(&self, what: Move) -> Result<Value> {
        match what {
            Move::Pack(id) => {
                let meta = self.meta(&id).context("There is no such session.")?;
                ensure!(!meta.in_turn, "Stop the agent first.");
                if let Some(tree) = &meta.worktree {
                    let _one = self
                        .tidying
                        .lock()
                        .expect("nothing panics while it has this");
                    tidy::bring_back(tree, self.store.is_trusted(&tree.origin))?;
                }
                ensure!(
                    git::root(&meta.cwd).is_some(),
                    "Only sessions in Git can move."
                );
                let items = debil_core::session::saved_items(meta.clone(), &self.store);
                let files = pack(&meta.cwd.clone(), &folder(self), meta, items)?;
                let about = files.iter().map(|file| {
                    let size = file.metadata().map(|about| about.len()).unwrap_or_default();
                    json!({ "file": file.file_name().map(|n| n.to_string_lossy()), "size": size })
                });
                Ok(about.collect())
            }
            Move::Read { file, from } => {
                let mut file = std::fs::File::open(own_file(self, &file.to_string_lossy())?)?;
                file.seek(SeekFrom::Start(from))?;
                let mut data = Vec::new();
                file.take(PART).read_to_end(&mut data)?;
                Ok(json!(STANDARD.encode(data)))
            }
            Move::Write { name, from, data } => {
                std::fs::create_dir_all(folder(self))?;
                let mut options = std::fs::OpenOptions::new();
                let options = options.create(true).write(true).truncate(from == 0);
                let mut file = options.open(own_file(self, &name)?)?;
                file.seek(SeekFrom::Start(from))?;
                file.write_all(&STANDARD.decode(data)?)?;
                Ok(Value::Null)
            }
            Move::Unpack { name } => {
                own_file(self, &name)?;
                let trees = self.store.worktrees_dir();
                let done = unpack(&folder(self), &name, &self.projects(), &trees);
                self.moving(Move::Drop(name.clone()))?;
                let (meta, items) = done?;
                let reference = format!("refs/pairbench/move/{name}");
                let _ = run(&meta.cwd, &["update-ref", "-d", &reference]);
                if let Some(tree) = &meta.worktree {
                    let trusted = self.store.is_trusted(&tree.origin);
                    let ready = customize::after_worktree(&tree.origin, &tree.path, trusted);
                    if let Err(error) = ready {
                        log::warn!("the worktree of a moved session is not ready: {error}");
                    }
                }
                // Without a base, or what was not committed would count as old and be deleted.
                self.tidy.note(&[&SessionMeta {
                    base: None,
                    ..meta.clone()
                }])?;
                let id = meta.id.clone();
                self.adopt(meta, items);
                Ok(json!(id))
            }
            Move::Drop(name) => {
                own_file(self, &name)?;
                for end in ["json", "bundle"] {
                    let _ = std::fs::remove_file(folder(self).join(format!("{name}.{end}")));
                }
                Ok(Value::Null)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_arrives_as_it_was() {
        let root = tempfile::tempdir().unwrap();
        let at = |name: &str| root.path().join(name);
        let git = |dir: &Path, args: &[&str]| run(dir, args).unwrap();
        std::fs::create_dir(at("far")).unwrap();
        git(&at("far"), &["init", "-q", "--bare", "-b", "main"]);
        let far = at("far").display().to_string();
        for name in ["one", "two"] {
            git(root.path(), &["clone", "-q", &far, name]);
            git(&at(name), &["config", "user.email", "t@example.com"]);
            git(&at(name), &["config", "user.name", "t"]);
            if name == "one" {
                std::fs::write(at("one/a.txt"), "a\n").unwrap();
                git(&at("one"), &["add", "."]);
                git(&at("one"), &["commit", "-qm", "first"]);
                git(&at("one"), &["push", "-q", "origin", "HEAD:main"]);
            }
        }
        let one = at("one");
        std::fs::write(one.join("b.txt"), "b\n").unwrap();
        git(&one, &["add", "."]);
        git(&one, &["commit", "-qm", "second"]);
        std::fs::write(one.join("a.txt"), "changed\n").unwrap();
        std::fs::write(one.join("new.txt"), "new\n").unwrap();
        let meta = SessionMeta {
            title: "Mend it".into(),
            cwd: one.clone(),
            agent: "codex".into(),
            usage: Usage {
                input: 7,
                context: 5,
                cost: Some(0.5),
                ..Usage::default()
            },
            ..SessionMeta::default()
        };
        let files = pack(&one, &at("moves"), meta.clone(), vec![]).unwrap();
        assert_eq!(files.len(), 2);
        let (moved, _) = unpack(&at("moves"), &meta.id, &[at("two")], &at("trees")).unwrap();
        let read = |name: &str| std::fs::read_to_string(moved.cwd.join(name)).unwrap();
        assert_eq!(
            (read("a.txt"), read("b.txt"), read("new.txt")),
            ("changed\n".into(), "b\n".into(), "new\n".into())
        );
        let log = git(&moved.cwd, &["log", "--format=%s"]);
        assert_eq!(log, "second\nfirst\n");
        let status = git(&moved.cwd, &["status", "--short"]);
        assert_eq!(status, " M a.txt\n?? new.txt\n");
        let used = (moved.usage.input, moved.usage.context, moved.usage.cost);
        assert_eq!(used, (7, 0, Some(0.5)));
        assert_eq!(moved.past["codex"].before.input, 7);
        assert!(moved.handoff == Some(0) && moved.worktree.is_some());
        assert_eq!(git(&one, &["status", "--short"]), " M a.txt\n?? new.txt\n");
        assert!(unpack(&at("moves"), &meta.id, &[], &at("trees")).is_err());
        git(&one, &["remote", "remove", "origin"]);
        pack(&one, &at("moves"), meta.clone(), vec![]).unwrap();
        let error = unpack(&at("moves"), &meta.id, &[at("two")], &at("trees")).unwrap_err();
        assert!(error.to_string().contains("has no remote"), "{error}");
    }
}
