//! A folder on another computer, with a stand-in for `ssh` that runs the server right here.
//! There is a server only for Linux.
#![cfg(target_os = "linux")]

use debil_core::config::{Agent, Backend};
use debil_core::event::{Command, Event};
use debil_core::host::{self, Host};
use debil_core::oauth::Logins;
use debil_core::provider::SessionSpec;
use debil_core::rules::RuleStore;
use debil_core::runtime::Runtime;
use debil_core::{askpass, customize, git, tools};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Command as Program;
use std::sync::Arc;

const SSH: &str = "#!/bin/sh
echo \"$@\" >> \"$HOME/calls\"
case \"$*\" in *'-O forward'*) echo 'mux_client_forward: refused' >&2; exit 255;; esac
while [ \"$1\" != -- ]; do shift; done
[ \"$2\" = closed ] && echo 'ssh: connect to host closed port 22: Connection refused' >&2 && exit 255
case \"$2\" in locked|refused)
  [ \"$(\"$SSH_ASKPASS\" 'Password: ')\" = secret ] || { echo 'box: Permission denied (password).' >&2; exit 255; };;
esac
shift 2; unset DEBIL_ASKPASS
echo Welcome
exec sh -c \"$*\"
";

fn run(dir: &Path, args: &[&str]) {
    let done = Program::new("git").current_dir(dir).args(args).output();
    assert!(done.unwrap().status.success(), "git {args:?}");
}

#[test]
fn works_in_a_folder_on_another_computer() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let bin = root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    std::fs::write(bin.join("ssh"), SSH).unwrap();
    std::fs::set_permissions(bin.join("ssh"), PermissionsExt::from_mode(0o755)).unwrap();
    for machine in ["x86_64", "aarch64"] {
        let place = bin.join(format!("debil-server-{machine}"));
        symlink(env!("CARGO_BIN_EXE_debil-server"), place).unwrap();
    }
    let path = std::env::var("PATH").unwrap();
    // The only test in this file, so nobody else reads these meanwhile.
    unsafe {
        std::env::set_var("PATH", format!("{}:{path}", bin.display()));
        std::env::set_var("DEBIL_SERVER_DIR", &bin);
        std::env::set_var("HOME", &root);
        std::env::set_var("SHELL", "/bin/sh");
        for name in [
            "XDG_CACHE_HOME",
            "XDG_DATA_HOME",
            "XDG_CONFIG_HOME",
            "DEBIL_DATA_DIR",
        ] {
            std::env::remove_var(name);
        }
    }

    let real = root.join("app");
    std::fs::create_dir_all(real.join(".devin/rules")).unwrap();
    std::fs::write(real.join("a.txt"), "one\n").unwrap();
    std::fs::write(real.join(".devin/rules/style.md"), "Be brief.").unwrap();
    run(&real, &["init", "-q", "-b", "main"]);
    run(&real, &["config", "user.name", "T"]);
    run(&real, &["config", "user.email", "t@example.com"]);
    run(&real, &["add", "-A"]);
    run(&real, &["commit", "-qm", "First"]);

    let host = Host::ssh("box").unwrap();
    // The home folder is only known over there.
    let dir = host::canonicalize(&host.join("/~/app")).unwrap();
    assert_eq!(dir, host.join(&real));
    assert!(host.is_connected() && host::is_dir(&dir));
    assert!(
        host::folders(&host.join(&root))
            .unwrap()
            .contains(&"app".into())
    );

    assert_eq!(git::root(&dir), Some(dir.clone()));
    assert_eq!(git::branch(&dir).as_deref(), Some("main"));
    host::write(&dir.join("new/b.txt"), "two\n").unwrap();
    assert_eq!(std::fs::read(real.join("new/b.txt")).unwrap(), b"two\n");
    assert!(git::changes(&dir, None).unwrap().contains("+two"));
    let tree = git::create_worktree(&dir, Path::new("/unused"), "try").unwrap();
    assert!(
        tree.path
            .starts_with(host.join(root.join(".local/share/debil/worktrees")))
    );
    assert!(host::is_file(&tree.path.join("a.txt")));
    assert!(git::worktrees(&dir).unwrap().contains(&tree));
    git::remove_worktree(&dir, &tree.path).unwrap();
    let error = git::remove_worktree(&dir, &tree.path).unwrap_err();
    assert!(error.to_string().starts_with("git worktree"), "{error}");

    // A program over there that a page of the browser wants to see.
    let site = TcpListener::bind("localhost:0").unwrap();
    let port = site.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in site.incoming().flatten() {
            let mut text = String::new();
            stream.read_to_string(&mut text).unwrap();
            write!(stream, "{}!", text.repeat(50_000)).unwrap();
        }
    });
    assert!(host.call::<bool>("listens", (port,)).unwrap());
    assert!(!host.call::<bool>("listens", (1u16,)).unwrap());
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let here = free.local_addr().unwrap().port();
    let taken = host.forward(here, port).unwrap_err().to_string();
    assert!(taken.contains("in use"), "{taken}");
    drop(free);
    host.forward(here, port).unwrap();
    for _ in 0..2 {
        let mut stream = TcpStream::connect(("127.0.0.1", here)).unwrap();
        stream.write_all(b"hello").unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        assert_eq!(text.len(), 250_001);
        assert!(text.ends_with("hello!"));
    }

    let (files, more) = tools::files(&dir, 10);
    assert!(files.contains(&"a.txt".into()) && !more);
    let found = customize::load(&dir, false);
    assert_eq!(found.rules[0].path, dir.join(".devin/rules/style.md"));

    // A server for one person, whose password must not get into git.
    let file = dir.join(".devin/mcp_config.local.json");
    let config = customize::McpConfig {
        command: "x".into(),
        ..Default::default()
    };
    customize::add_server(&file, "mine", &config).unwrap();
    customize::keep_out_of_git(&file).unwrap();
    let ignored = std::fs::read_to_string(real.join(".devin/.gitignore")).unwrap();
    assert!(ignored.contains("mcp_config.local.json"), "{ignored}");
    let server = customize::load(&dir, true).servers.remove(0);
    customize::set_server_disabled(&server, true).unwrap();
    assert!(customize::load(&dir, true).servers[0].config.disabled);
    customize::remove_server(&server).unwrap();
    assert!(customize::load(&dir, true).servers.is_empty());
    for name in ["mcp_config.local.json", ".gitignore"] {
        std::fs::remove_file(real.join(".devin").join(name)).unwrap();
    }

    // A session: the agent is a program that is only started over there.
    let agent = real.join("agent.sh");
    std::fs::write(&agent, "#!/bin/sh\npwd > ran\necho broken >&2\nexit 3\n").unwrap();
    std::fs::set_permissions(&agent, PermissionsExt::from_mode(0o755)).unwrap();
    let runtime = Runtime::new();
    let spec = SessionSpec {
        original: None,
        agent: Agent {
            backend: Backend::Acp,
            command: agent.display().to_string(),
            ..Agent::default()
        },
        cwd: dir.clone(),
        extra: vec![],
        project: dir.clone(),
        mode: Default::default(),
        agent_mode: None,
        agent_options: Default::default(),
        model: None,
        resume: None,
        fork: false,
        clean: false,
        short: false,
        context_file: root.join("context.json"),
        rules: Arc::new(RuleStore::load(root.join("rules.json"))),
        session: "s1".into(),
        trusted: false,
        team: Default::default(),
        tuning: Default::default(),
        memory_file: root.join("memory.md"),
        browser: None,
        debugger: None,
        terminal_app: None,
        android: None,
        computer: None,
        logins: Logins::new().0,
        bridge: None,
        given: vec![],
    };
    let mut handle = runtime.start(spec);
    handle.commands.send(Command::Prompt("go".into())).unwrap();
    let mut events = Vec::new();
    while let Some(event) = handle.events.blocking_recv() {
        events.push(event);
    }
    let snapshot = |e: &Event| matches!(e, Event::Snapshot { dir: d, .. } if *d == dir);
    assert!(events.iter().any(snapshot), "{events:?}");
    let failed = |e: &Event| matches!(e, Event::Stopped { error: Some(_) });
    assert!(events.last().is_some_and(failed), "{events:?}");
    let ran = std::fs::read_to_string(real.join("ran")).unwrap();
    assert_eq!(ran.trim(), real.display().to_string());

    // One connection did all of it, except for what the browser asked.
    let calls = std::fs::read_to_string(root.join("calls")).unwrap();
    assert_eq!(
        calls
            .lines()
            .filter(|l| l.contains("-- box ") && !l.contains(&format!("connect {port}")))
            .count(),
        1
    );
    let error = host::canonicalize(&Host::ssh("closed").unwrap().join("/~")).unwrap_err();
    assert!(error.to_string().contains("Connection refused"), "{error}");

    // The stand-in asks for a password. Without a window it is not even tried.
    let home = |name: &str| host::canonicalize(&Host::ssh(name).unwrap().join("/~"));
    let server = env!("CARGO_BIN_EXE_debil-server").into();
    askpass::listen(server, |question| {
        assert_eq!(question.text, "Password: ");
        if question.server == "locked" {
            question.answer.send("secret".into()).unwrap();
        }
    })
    .unwrap();
    assert!(home("locked").is_ok());
    let error = home("refused").unwrap_err();
    assert!(error.to_string().contains("did not accept"), "{error}");
}
