use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

pub const FILE: &str = ".pairbench/project.yaml";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Project {
    pub prepare: Option<String>,
    pub copy: Vec<PathBuf>,
    pub buttons: BTreeMap<String, String>,
}

pub fn load(dir: &Path) -> Result<Project> {
    let root = crate::git::root(dir).unwrap_or_else(|| dir.into());
    let path = root.join(FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_saphyr::from_str(&text).with_context(|| path.display().to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Project::default()),
        Err(error) => Err(error).with_context(|| path.display().to_string()),
    }
}

pub fn set_up(dir: &Path, tree: &Path) -> Result<()> {
    let project = load(dir)?;
    let root = crate::git::root(dir).unwrap_or_else(|| dir.into());
    for name in &project.copy {
        let inside = name
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
        ensure!(inside, "{} is not a path in the project", name.display());
        let (from, to) = (root.join(name), tree.join(name));
        if from.exists() && !to.exists() {
            crate::undo::copy_all(&from, &to).with_context(|| name.display().to_string())?;
        }
    }
    let Some(prepare) = &project.prepare else {
        return Ok(());
    };
    let done = Command::new("nice")
        .args(["-n", "10", "bash", "-c", prepare])
        .current_dir(tree)
        .env("ROOT_WORKSPACE_PATH", &root)
        .stdin(std::process::Stdio::null())
        .output()?;
    let said = [done.stdout, done.stderr].concat();
    let said = String::from_utf8_lossy(&said);
    let end: Vec<&str> = said.trim().lines().rev().take(10).collect();
    let end: Vec<&str> = end.into_iter().rev().collect();
    ensure!(
        done.status.success(),
        "“{prepare}” failed:\n{}",
        end.join("\n")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worktree_gets_its_files_and_is_prepared() {
        let root = tempfile::tempdir().unwrap();
        let (dir, tree) = (root.path().join("dir"), root.path().join("tree"));
        std::fs::create_dir_all(dir.join(".pairbench")).unwrap();
        std::fs::create_dir(&tree).unwrap();
        std::fs::write(dir.join(".env"), "A=1").unwrap();
        let write = |text: &str| std::fs::write(dir.join(FILE), text).unwrap();
        write("prepare: cp .env made\ncopy: [.env, missing]\nbuttons:\n  Тесты: cargo test\n");
        set_up(&dir, &tree).unwrap();
        assert_eq!(std::fs::read_to_string(tree.join("made")).unwrap(), "A=1");
        assert_eq!(load(&dir).unwrap().buttons["Тесты"], "cargo test");
        write("copy: [../x]");
        assert!(set_up(&dir, &tree).is_err());
        write("prepare: echo why; exit 3");
        assert!(set_up(&dir, &tree).unwrap_err().to_string().contains("why"));
    }
}
