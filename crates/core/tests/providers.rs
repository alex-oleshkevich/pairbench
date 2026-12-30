//! Every provider against a scripted counterpart. This binary starts itself again with
//! `FAKE_AGENT` set to play the other side, so no agent has to be installed.

use agent_client_protocol::v1::schema as acp;
use debil_core::config::{Agent, Backend};
use debil_core::event::*;
use debil_core::provider::SessionSpec;
use debil_core::rules::{Effect, Rule, RuleStore};
use debil_core::runtime::{Handle, Runtime};
use debil_core::sandbox;
use debil_core::store::{Team, Tuning};
use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--mcp") {
        return debil_core::bridge::pipe().unwrap();
    }
    if let Ok(kind) = std::env::var("FAKE_AGENT") {
        return fake(&kind);
    }
    // The servers and hooks of whoever runs this must not take part.
    let home = tempfile::tempdir().unwrap();
    // SAFETY: nothing else runs yet.
    unsafe {
        std::env::set_var("HOME", home.path());
        for name in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "COPILOT_HOME"] {
            std::env::remove_var(name);
        }
    }
    let filter = std::env::args()
        .skip(1)
        .find(|a| !a.starts_with('-'))
        .unwrap_or_default();
    let tests: &[(&str, fn())] = &[
        ("claude_approval_and_result", claude_approval_and_result),
        ("claude_is_told_the_rules", claude_is_told_the_rules),
        (
            "stop_does_not_wait_for_sign_ins",
            stop_does_not_wait_for_sign_ins,
        ),
        (
            "acp_says_which_servers_are_left_out",
            acp_says_which_servers_are_left_out,
        ),
        (
            "claude_rules_hold_before_the_call",
            claude_rules_hold_before_the_call,
        ),
        (
            "claude_starts_over_when_the_session_is_gone",
            claude_starts_over_when_the_session_is_gone,
        ),
        (
            "an_agent_that_ignores_stop_is_ended",
            an_agent_that_ignores_stop_is_ended,
        ),
        (
            "stop_is_heard_while_the_files_are_noted",
            stop_is_heard_while_the_files_are_noted,
        ),
        ("a_crash_shows_stderr", a_crash_shows_stderr),
        ("quitting_leaves_no_agents", quitting_leaves_no_agents),
        (
            "codex_ends_a_command_only_when_it_is_told_to",
            codex_ends_a_command_only_when_it_is_told_to,
        ),
        (
            "codex_shows_a_subagent_until_it_ends",
            codex_shows_a_subagent_until_it_ends,
        ),
        (
            "codex_approval_and_every_request_answered",
            codex_approval_and_every_request_answered,
        ),
        (
            "acp_permission_allow_and_cancel",
            acp_permission_allow_and_cancel,
        ),
        (
            "acp_starts_over_when_loading_fails",
            acp_starts_over_when_loading_fails,
        ),
        (
            "acp_messages_match_the_schema",
            acp_messages_match_the_schema,
        ),
        (
            "any_agent_can_use_the_browser",
            any_agent_can_use_the_browser,
        ),
        ("any_agent_can_use_a_terminal_app", any_agent_can_use_a_terminal_app),
        ("openai_terminal_app_asks_like_a_command", openai_terminal_app_asks_like_a_command),
        ("openai_terminal_app_in_the_sandbox", openai_terminal_app_in_the_sandbox),
        ("openai_terminal_app_in_smart_mode", openai_terminal_app_in_smart_mode),
        (
            "every_agent_works_in_all_folders",
            every_agent_works_in_all_folders,
        ),
        (
            "claude_ask_mode_and_rules_cover_every_shell",
            claude_ask_mode_and_rules_cover_every_shell,
        ),
        (
            "claude_shows_what_a_background_agent_said",
            claude_shows_what_a_background_agent_said,
        ),
        (
            "claude_shows_the_mode_it_fell_back_to",
            claude_shows_the_mode_it_fell_back_to,
        ),
        (
            "claude_shows_the_plan_that_was_asked_about",
            claude_shows_the_plan_that_was_asked_about,
        ),
        (
            "claude_keeps_requests_of_background_agents",
            claude_keeps_requests_of_background_agents,
        ),
        ("one_subagent_can_be_stopped", one_subagent_can_be_stopped),
        (
            "codex_subagent_edits_and_network_keep_to_the_rules",
            codex_subagent_edits_and_network_keep_to_the_rules,
        ),
        (
            "codex_is_told_about_rules_folders_and_the_model",
            codex_is_told_about_rules_folders_and_the_model,
        ),
        ("acp_titles_allow_nothing", acp_titles_allow_nothing),
        ("acp_files_ask_first", acp_files_ask_first),
        ("acp_sign_in_in_the_middle", acp_sign_in_in_the_middle),
        ("acp_terminal_sign_in", acp_terminal_sign_in),
        (
            "acp_links_pictures_and_titles",
            acp_links_pictures_and_titles,
        ),
        ("acp_forms_options_and_plans", acp_forms_options_and_plans),
        (
            "acp_a_refused_model_is_not_kept",
            acp_a_refused_model_is_not_kept,
        ),
        (
            "acp_replay_still_sets_options",
            acp_replay_still_sets_options,
        ),
        (
            "effort_and_speed_reach_the_agent",
            effort_and_speed_reach_the_agent,
        ),
        ("openai_tool_loop", openai_tool_loop),
        ("openai_commands_in_a_sandbox", openai_commands_in_a_sandbox),
        (
            "openai_leaves_the_sandbox_by_rule",
            openai_leaves_the_sandbox_by_rule,
        ),
        (
            "openai_sandbox_keeps_settings_and_secrets",
            openai_sandbox_keeps_settings_and_secrets,
        ),
        (
            "openai_asks_for_secret_and_control_files",
            openai_asks_for_secret_and_control_files,
        ),
        ("openai_deletes_a_file", openai_deletes_a_file),
        (
            "openai_question_that_stood_open",
            openai_question_that_stood_open,
        ),
        (
            "openai_denied_rule_and_broken_calls",
            openai_denied_rule_and_broken_calls,
        ),
        (
            "openai_asks_before_it_reads_what_git_ignores",
            openai_asks_before_it_reads_what_git_ignores,
        ),
        (
            "openai_retries_and_reports_errors",
            openai_retries_and_reports_errors,
        ),
        (
            "openai_cut_connection_and_stop",
            openai_cut_connection_and_stop,
        ),
        (
            "a_late_stop_spares_the_next_turn",
            a_late_stop_spares_the_next_turn,
        ),
        (
            "openai_uses_skills_rules_and_memory",
            openai_uses_skills_rules_and_memory,
        ),
        (
            "openai_subagent_and_sidekick_work_below_their_card",
            openai_subagent_and_sidekick_work_below_their_card,
        ),
        (
            "openai_works_alone_when_told_to",
            openai_works_alone_when_told_to,
        ),
        (
            "openai_plan_is_approved_with_edits",
            openai_plan_is_approved_with_edits,
        ),
        (
            "openai_smart_mode_asks_a_reviewer",
            openai_smart_mode_asks_a_reviewer,
        ),
        (
            "openai_guidance_joins_the_turn_with_a_picture",
            openai_guidance_joins_the_turn_with_a_picture,
        ),
        (
            "openai_stop_keeps_guidance_for_the_next_turn",
            openai_stop_keeps_guidance_for_the_next_turn,
        ),
        ("openai_mcp_server_and_hooks", openai_mcp_server_and_hooks),
        ("openai_hooks_know_everything", openai_hooks_know_everything),
        ("openai_skills_have_a_say", openai_skills_have_a_say),
        ("openai_mcp_servers_come_back", openai_mcp_servers_come_back),
        (
            "openai_condenses_within_one_turn",
            openai_condenses_within_one_turn,
        ),
        (
            "openai_goes_on_after_a_break_and_the_limit",
            openai_goes_on_after_a_break_and_the_limit,
        ),
        (
            "openai_stops_when_nothing_changes",
            openai_stops_when_nothing_changes,
        ),
        (
            "openai_adapts_to_what_a_model_takes",
            openai_adapts_to_what_a_model_takes,
        ),
        (
            "openai_subagents_work_at_the_same_time",
            openai_subagents_work_at_the_same_time,
        ),
        (
            "openai_subagents_that_clash_are_settled",
            openai_subagents_that_clash_are_settled,
        ),
        (
            "openai_subagents_take_turns_without_git",
            openai_subagents_take_turns_without_git,
        ),
        (
            "openai_a_subagent_reports_from_the_background",
            openai_a_subagent_reports_from_the_background,
        ),
        (
            "openai_questions_of_two_subagents_are_answered_in_any_order",
            openai_questions_of_two_subagents_are_answered_in_any_order,
        ),
        (
            "openai_subagents_below_a_subagent",
            openai_subagents_below_a_subagent,
        ),
        (
            "openai_a_stop_reaches_all_subagents",
            openai_a_stop_reaches_all_subagents,
        ),
        (
            "openai_one_subagent_is_stopped",
            openai_one_subagent_is_stopped,
        ),
        (
            "openai_adaptive_needs_two_models",
            openai_adaptive_needs_two_models,
        ),
        (
            "openai_computer_is_taken_back",
            openai_computer_is_taken_back,
        ),
        (
            "openai_condenses_a_long_conversation",
            openai_condenses_a_long_conversation,
        ),
        (
            "openai_adaptive_picks_by_difficulty",
            openai_adaptive_picks_by_difficulty,
        ),
    ];
    let mut failed = 0;
    for (name, test) in tests.iter().filter(|t| t.0.contains(&filter)) {
        let ok = std::panic::catch_unwind(test).is_ok();
        println!("test {name} ... {}", if ok { "ok" } else { "FAILED" });
        failed += usize::from(!ok);
    }
    if failed > 0 {
        println!("{failed} failed");
        std::process::exit(1);
    }
}

// ---- Harness ----

struct Run {
    handle: Handle,
    runtime: Runtime,
    rules: Arc<RuleStore>,
    dir: tempfile::TempDir,
    seen: Vec<Event>,
}

fn agent(backend: Backend, kind: &str) -> Agent {
    Agent {
        id: "fake".into(),
        name: "Fake".into(),
        backend,
        command: std::env::current_exe().unwrap().display().to_string(),
        env: [("FAKE_AGENT".to_string(), kind.to_string())].into(),
        ..Agent::default()
    }
}

fn start(agent: Agent, change: impl FnOnce(&mut SessionSpec)) -> Run {
    let dir = tempfile::tempdir().unwrap();
    let rules = Arc::new(RuleStore::load(dir.path().join("rules.json")));
    let cwd = dir.path().join("work");
    std::fs::create_dir(&cwd).unwrap();
    let mut spec = SessionSpec {
        original: None,
        agent,
        project: cwd.clone(),
        cwd,
        extra: vec![],
        mode: Mode::Code,
        agent_mode: None,
        agent_options: Default::default(),
        model: Some("m".into()),
        resume: None,
        fork: false,
        clean: false,
        short: false,
        context_file: dir.path().join("context.json"),
        rules: rules.clone(),
        session: "s".into(),
        trusted: true,
        team: Team::Single,
        tuning: Default::default(),
        memory_file: dir.path().join("memory.md"),
        browser: None,
        debugger: None,
        terminal_app: None,
        android: None,
        computer: None,
        logins: debil_core::oauth::Logins::new().0,
        bridge: None,
        given: vec![],
    };
    change(&mut spec);
    let runtime = Runtime::new();
    let handle = runtime.start(spec);
    Run {
        handle,
        runtime,
        rules,
        dir,
        seen: vec![],
    }
}

impl Run {
    fn send(&self, command: Command) {
        self.handle.commands.send(command).unwrap();
    }

    fn prompt(&self, text: &str) {
        self.send(Command::Prompt(text.into()));
    }

    fn allow(&self, id: &str) {
        self.send(Command::Answer {
            request: id.into(),
            answer: Answer::Allow { command: None },
        });
    }

    fn next(&mut self) -> Event {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(event) = self.handle.events.try_recv() {
                self.seen.push(event.clone());
                return event;
            }
            assert!(
                Instant::now() < deadline,
                "nothing arrived; seen: {:#?}",
                self.seen
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn request(&mut self) -> Request {
        loop {
            match self.next() {
                Event::Request(request) => return request,
                Event::TurnEnded { .. } | Event::Stopped { .. } => {
                    panic!("ended without asking: {:#?}", self.seen)
                }
                _ => {}
            }
        }
    }

    fn end(&mut self) -> TurnEnd {
        loop {
            match self.next() {
                Event::TurnEnded { end } => return end,
                Event::Request(request) => panic!("unexpected request {request:?}"),
                Event::Stopped { error } => panic!("stopped: {error:?}"),
                _ => {}
            }
        }
    }

    fn next_tool(&mut self) {
        let is_tool = |event: &Event| matches!(event, Event::Item(item) if matches!(item.body, Body::Tool(_)));
        while !is_tool(&self.next()) {}
    }

    fn stopped(&mut self) -> Option<String> {
        loop {
            if let Event::Stopped { error } = self.next() {
                return error;
            }
        }
    }

    fn text(&self) -> String {
        let parts = self.seen.iter().filter_map(|e| match e {
            Event::Delta {
                channel: Channel::Assistant,
                text,
                ..
            } => Some(text.as_str()),
            Event::Item(Item {
                body: Body::Assistant { text },
                ..
            }) => Some(text),
            _ => None,
        });
        parts.collect()
    }

    fn notices(&self) -> String {
        let texts = self.seen.iter().filter_map(|e| match e {
            Event::Item(Item {
                body: Body::Notice { text, .. },
                ..
            }) => Some(text.as_str()),
            _ => None,
        });
        texts.collect::<Vec<_>>().join("\n")
    }

    fn tools(&self) -> Vec<Tool> {
        let mut last: Vec<(String, Tool)> = vec![];
        for event in &self.seen {
            if let Event::Item(Item {
                id,
                body: Body::Tool(tool),
                ..
            }) = event
            {
                last.retain(|t| t.0 != *id);
                last.push((id.clone(), tool.clone()));
            }
        }
        last.into_iter().map(|t| t.1).collect()
    }
}

fn rule(spec: &SessionSpec, effect: Effect, pattern: &str) {
    let rule = Rule::parse(effect, pattern).unwrap();
    spec.rules.add(&spec.cwd, rule).unwrap();
}

// ---- Claude ----

fn claude_approval_and_result() {
    let mut run = start(agent(Backend::Claude, "claude"), |_| {});
    run.prompt("run");
    let request = run.request();
    assert!(
        matches!(&request.kind, RequestKind::Command { command, editable: true, .. } if command == "ls")
    );
    let answer = Answer::Allow {
        command: Some("ls -a".into()),
    };
    run.send(Command::Answer {
        request: request.id,
        answer,
    });
    assert_eq!(run.end(), TurnEnd::Completed);
    let tool = &run.tools()[0];
    assert_eq!(
        (tool.status, tool.output.as_str()),
        (ToolStatus::Done, "ran ls -a")
    );
    assert_eq!(tool.title, "ls -a", "the command that ran is the one shown");
    assert!(
        run.seen
            .iter()
            .any(|e| matches!(e, Event::ProviderSession { id } if id == "sess-1"))
    );
    assert!(
        run.seen
            .iter()
            .any(|e| matches!(e, Event::Usage(u) if u.cost == Some(0.5) && u.window == 1000))
    );
    run.prompt("odd request");
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(run.text().contains("answered: error"), "{}", run.text());
}

fn stop_does_not_wait_for_sign_ins() {
    // It takes connections and never says anything.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", silent.local_addr().unwrap());
    let url = format!("{base}/mcp");
    let mut run = start(agent(Backend::Claude, "claude"), |spec| {
        let token = json!({ "access_token": "a", "token_type": "bearer", "refresh_token": "r",
            "expires_in": 1 });
        let login = json!({ "client_id": "me", "token_response": token, "granted_scopes": [],
            "token_received_at": 1, "issuer": base });
        spec.logins
            .set(&url, serde_json::from_value(login).unwrap());
        let servers = json!({ "mcpServers": { "far": { "url": url } } });
        let file = spec.cwd.join(".devin/mcp_config.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, servers.to_string()).unwrap();
    });
    run.prompt("run");
    silent.accept().unwrap();
    let begun = std::time::Instant::now();
    run.send(Command::Shutdown);
    run.stopped();
    assert!(begun.elapsed() < Duration::from_secs(10));
}

fn claude_is_told_the_rules() {
    let mut run = start(agent(Backend::Claude, "claude"), |_| {});
    let dir = run.dir.path().to_owned();
    write(&dir, "AGENTS.md", "Use tabs.");
    write(&dir, "CLAUDE.md", "It reads this itself.");
    write(
        &dir,
        ".devin/skills/ship/SKILL.md",
        "---\ndescription: Ships it\n---\nGo",
    );
    write(
        &dir,
        ".devin/agents/checker.md",
        "---\ndescription: Checks\n---\nYou check.",
    );
    run.prompt("told");
    assert_eq!(run.end(), TurnEnd::Completed);
    let text = run.text();
    assert!(text.contains("--append-system-prompt=") && text.contains("Use tabs."));
    assert!(text.contains("SKILL.md: Ships it") && !text.contains("reads this itself"));
    assert!(
        text.contains(r#""checker":{"description":"Checks","prompt":"You check."}"#),
        "{text}"
    );
    assert!(text.contains(".devin/skills/ship/**"), "{text}");
}

fn acp_says_which_servers_are_left_out() {
    let mut run = start(agent(Backend::Acp, "acp"), |_| {});
    let servers = json!({ "mcpServers": { "far": { "url": "https://far.example/mcp" },
        "lost": { "command": "no-such-program-here" }, "open": { "command": "${NOT_SET_9}" } } });
    write(
        run.dir.path(),
        ".devin/mcp_config.json",
        &format!("// Ours\n{servers}"),
    );
    run.prompt("text");
    assert_eq!(run.end(), TurnEnd::Completed);
    let seen = format!("{:?}", run.seen);
    for text in [
        "run as programs. Left out: far",
        "were not found: lost",
        "NOT_SET_9",
    ] {
        assert!(seen.contains(text), "{text}: {seen}");
    }
}

fn claude_rules_hold_before_the_call() {
    let mut run = start(agent(Backend::Claude, "claude"), |spec| {
        spec.rules
            .add(
                &spec.cwd,
                Rule::parse(Effect::Deny, "Edit(secret/**)").unwrap(),
            )
            .unwrap();
        spec.rules
            .add(
                &spec.cwd,
                Rule::parse(Effect::Ask, "Exec(git push*)").unwrap(),
            )
            .unwrap();
    });
    run.prompt("hooks");
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(run.text().contains("[deny][ask][none]"), "{}", run.text());
}

fn claude_ask_mode_and_rules_cover_every_shell() {
    let mut run = start(agent(Backend::Claude, "claude"), |spec| {
        rule(spec, Effect::Deny, "Exec(git push*)");
    });
    run.prompt("shells");
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(run.text().contains("[deny][none]"), "{}", run.text());

    let mut run = start(agent(Backend::Claude, "claude"), |spec| {
        spec.mode = Mode::Ask
    });
    run.prompt("shells");
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(run.text().contains("[deny][deny]"), "{}", run.text());
}

fn claude_shows_what_a_background_agent_said() {
    let mut run = start(agent(Backend::Claude, "claude"), |_| {});
    run.prompt("behind");
    assert_eq!(run.end(), TurnEnd::Completed);
    let again = run.next();
    assert!(
        matches!(&again, Event::Item(Item { body: Body::Tool(tool), .. }) if tool.status == ToolStatus::Running && tool.output.is_empty()),
        "{again:?}"
    );
    while run.tools()[0].status == ToolStatus::Running {
        run.next();
    }
    assert_eq!(run.tools()[0].output, "hello p2");
}

fn claude_shows_the_mode_it_fell_back_to() {
    let mut run = start(agent(Backend::Claude, "claude"), |spec| {
        spec.mode = Mode::Smart
    });
    run.prompt("no such mode");
    assert_eq!(run.end(), TurnEnd::Completed);
    let changed = |e: &Event| matches!(e, Event::ModeChanged { mode: Mode::Code });
    assert!(run.seen.iter().any(changed));
    assert!(run.text().contains("asked for acceptEdits"));

    let mut run = start(agent(Backend::Claude, "claude"), |spec| {
        spec.mode = Mode::Bypass
    });
    run.prompt("no bypass");
    assert_eq!(run.end(), TurnEnd::Completed);
    let changed = |e: &Event| matches!(e, Event::ModeChanged { mode: Mode::Smart });
    let told = |e: &Event| matches!(e, Event::Item(Item { body: Body::Notice { text, .. }, .. }) if text.contains("looks risky"));
    assert!(run.seen.iter().any(changed) && run.seen.iter().any(told));
}

fn claude_shows_the_plan_that_was_asked_about() {
    let mut run = start(agent(Backend::Claude, "claude"), |spec| {
        spec.mode = Mode::Plan
    });
    run.prompt("plan");
    while !matches!(run.next(), Event::Request(_)) {}
    assert_eq!(run.tools()[0].input["plan"], "new");
}

fn claude_keeps_requests_of_background_agents() {
    let mut run = start(agent(Backend::Claude, "claude"), |_| {});
    run.prompt("late");
    let request = run.request();
    assert_eq!(run.end(), TurnEnd::Completed);
    let closed = |e: &Event| matches!(e, Event::RequestClosed { .. });
    assert!(!run.seen.iter().any(closed), "it still waits");
    run.allow(&request.id);
    while !run.text().contains("late allow") {
        run.next();
    }
}

fn claude_starts_over_when_the_session_is_gone() {
    let mut run = start(agent(Backend::Claude, "claude"), |spec| {
        spec.resume = Some("missing".into())
    });
    run.prompt("hi");
    assert_eq!(run.end(), TurnEnd::Completed);
    let warned = |e: &Event| {
        matches!(
            e,
            Event::Item(Item {
                body: Body::Notice {
                    level: Level::Warning,
                    ..
                },
                ..
            })
        )
    };
    assert!(run.seen.iter().any(warned));
}

fn an_agent_that_ignores_stop_is_ended() {
    // Stop comes too late here, which must not end the agent.
    let mut idle = start(agent(Backend::Claude, "claude"), |_| {});
    idle.prompt("hi");
    assert_eq!(idle.end(), TurnEnd::Completed);
    idle.send(Command::Interrupt);

    let mut run = start(agent(Backend::Claude, "claude"), |_| {});
    run.prompt("hang");
    while !matches!(run.next(), Event::Delta { .. }) {}
    let begin = Instant::now();
    run.send(Command::Interrupt);
    assert_eq!(run.stopped(), None);
    let took = begin.elapsed();
    assert!(
        took > Duration::from_secs(4) && took < Duration::from_secs(10),
        "{took:?}"
    );
    std::thread::sleep(Duration::from_millis(300));
    idle.prompt("hi");
    assert_eq!(idle.end(), TurnEnd::Completed);
}

fn stop_is_heard_while_the_files_are_noted() {
    let mut run = start(agent(Backend::Claude, "claude"), |spec| {
        let git = |args: &[&str]| {
            let git = std::process::Command::new("git")
                .arg("-C")
                .arg(&spec.cwd)
                .args(args)
                .status();
            assert!(git.unwrap().success());
        };
        git(&["init", "-q"]);
        git(&["config", "filter.slow.clean", "sleep 3; cat"]);
        std::fs::write(spec.cwd.join(".gitattributes"), "slow filter=slow\n").unwrap();
        std::fs::write(spec.cwd.join("slow"), "x").unwrap();
    });
    let begin = Instant::now();
    run.prompt("hang");
    run.send(Command::Interrupt);
    assert_eq!(run.end(), TurnEnd::Interrupted);
    assert!(begin.elapsed() < Duration::from_secs(2));
    // The agent never heard of it and is there for the next one.
    run.prompt("hi");
    assert_eq!(run.end(), TurnEnd::Completed);
    let noted = |e: &Event| matches!(e, Event::Snapshot { .. });
    assert_eq!(run.seen.iter().filter(|e| noted(e)).count(), 1);
}

fn a_crash_shows_stderr() {
    let mut run = start(agent(Backend::Claude, "claude"), |_| {});
    run.prompt("die");
    let error = run.stopped().unwrap();
    assert!(
        error.contains("out of cheese") && error.contains("exit status: 3"),
        "{error}"
    );
}

fn quitting_leaves_no_agents() {
    let mut run = start(agent(Backend::Claude, "claude"), |_| {});
    run.prompt("grandchild");
    while !matches!(run.next(), Event::Delta { .. }) {}
    let pids: Vec<u32> = run
        .text()
        .split_whitespace()
        .map(|p| p.parse().unwrap())
        .collect();
    assert_eq!(pids.len(), 2);
    let alive = |pid: &u32| {
        let told = std::process::Command::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]).output();
        let stat = String::from_utf8(told.unwrap().stdout).unwrap();
        !stat.trim().is_empty() && !stat.trim().starts_with('Z')
    };
    assert!(pids.iter().all(alive));
    run.runtime.shutdown();
    std::thread::sleep(Duration::from_millis(100));
    assert!(!pids.iter().any(alive), "agent or its child survived");
}

/// Two of them run. The one that is stopped goes, and the other stays after the turn.
fn one_subagent_can_be_stopped() {
    for (backend, kind) in [(Backend::Claude, "claude"), (Backend::Codex, "codex")] {
        let mut run = start(agent(backend, kind), |_| {});
        run.prompt("agents");
        let mut titles = |count: usize| loop {
            if let Event::Tasks { tasks } = run.next()
                && tasks.len() == count
                && tasks.iter().all(|t| t.agent && !t.title.is_empty())
            {
                break tasks;
            }
        };
        let two = titles(2);
        assert_eq!(
            [&*two[0].title, &*two[1].title],
            ["First", "Second"],
            "{kind}"
        );
        run.send(Command::StopTask(two[0].id.clone()));
        assert_eq!(run.end(), TurnEnd::Completed);
        let left = run.seen.iter().rev().find_map(|e| match e {
            Event::Tasks { tasks } => Some(tasks.clone()),
            _ => None,
        });
        assert_eq!(left.unwrap(), two[1..], "{kind}");
    }
}

// ---- Codex ----

fn codex_ends_a_command_only_when_it_is_told_to() {
    let mut run = start(agent(Backend::Codex, "codex"), |_| {});
    let status = |run: &Run| {
        run.seen.iter().rev().find_map(|e| match e {
            Event::Item(Item {
                body: Body::Tool(tool),
                ..
            }) => Some(tool.status),
            _ => None,
        })
    };
    let tasks = |run: &mut Run, count: usize| loop {
        if let Event::Tasks { tasks } = run.next()
            && tasks.len() == count
        {
            break tasks;
        }
    };
    run.prompt("command");
    run.next_tool();
    run.send(Command::Interrupt);
    assert_eq!(run.end(), TurnEnd::Interrupted);
    tasks(&mut run, 0);
    run.next_tool();
    assert_eq!(status(&run), Some(ToolStatus::Stopped));

    run.prompt("server");
    let left = tasks(&mut run, 1);
    assert_eq!((&*left[0].title, left[0].agent), ("serve", false));
    assert_eq!(status(&run), Some(ToolStatus::Done));
    assert_eq!(run.end(), TurnEnd::Completed);
    run.send(Command::StopTask(left[0].id.clone()));
    tasks(&mut run, 0);
    run.next_tool();
    assert_eq!(status(&run), Some(ToolStatus::Stopped));

    run.prompt("stubborn server");
    let left = tasks(&mut run, 1);
    assert_eq!(run.end(), TurnEnd::Completed);
    run.send(Command::StopTask(left[0].id.clone()));
    while !run.notices().contains("could not stop the command: serve") {
        run.next();
    }
}

fn codex_shows_a_subagent_until_it_ends() {
    let mut run = start(agent(Backend::Codex, "codex"), |_| {});
    run.prompt("crew");
    assert_eq!(run.end(), TurnEnd::Completed);
    let cards: Vec<_> = run
        .seen
        .iter()
        .filter_map(|e| match e {
            Event::Item(Item {
                id,
                body: Body::Tool(tool),
                ..
            }) => Some((&**id, &*tool.title, tool.status)),
            _ => None,
        })
        .collect();
    let (first, second) = (
        |status| ("s1", "greeter", status),
        |status| ("s2", "greeter/poet", status),
    );
    let (running, done) = (ToolStatus::Running, ToolStatus::Done);
    assert_eq!(
        cards,
        [
            first(running),
            first(running),
            second(running),
            first(done),
            second(done)
        ]
    );
    let named = run.seen.iter().any(|e| match e {
        Event::Tasks { tasks } => {
            let titles: Vec<_> = tasks.iter().map(|task| &*task.title).collect();
            titles == ["greeter", "greeter/poet"]
        }
        _ => false,
    });
    assert!(named);
}

fn codex_approval_and_every_request_answered() {
    let mut run = start(agent(Backend::Codex, "codex"), |spec| {
        spec.rules
            .add(
                &spec.cwd,
                Rule::parse(Effect::Deny, "Edit(secret.txt)").unwrap(),
            )
            .unwrap();
    });
    run.prompt("run");
    let request = run.request();
    assert!(matches!(&request.kind, RequestKind::Command { command, .. } if command == "ls -la"));
    run.allow(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(
        run.text().contains(r#"{"decision":"accept"}"#),
        "{}",
        run.text()
    );

    run.prompt("edits");
    let request = run.request();
    assert!(
        matches!(&request.kind, RequestKind::Edit { paths, .. } if paths[0].ends_with("secret.txt")),
        "{request:?}"
    );
    run.send(Command::Answer {
        request: request.id,
        answer: Answer::Deny { feedback: None },
    });
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(
        run.text().contains("ok.txt accept") && run.text().contains("secret.txt decline"),
        "{}",
        run.text()
    );

    run.prompt("all");
    loop {
        match run.next() {
            Event::Request(Request {
                id,
                kind: RequestKind::Questions { questions },
                ..
            }) => {
                assert_eq!(questions[0].options.len(), 1);
                run.send(Command::Answer {
                    request: id,
                    answer: Answer::Questions(vec![vec!["Yes".into()]]),
                });
            }
            Event::Request(request) => run.allow(&request.id),
            Event::TurnEnded { end } => {
                assert_eq!(end, TurnEnd::Completed);
                break;
            }
            Event::Stopped { error } => panic!("{error:?}"),
            _ => {}
        }
    }
    assert!(run.text().contains("answered 10 of 10"), "{}", run.text());
}

fn codex_subagent_edits_and_network_keep_to_the_rules() {
    let mut run = start(agent(Backend::Codex, "codex"), |spec| {
        rule(spec, Effect::Deny, "Edit(secret.txt)");
    });
    run.prompt("far edits");
    let request = run.request();
    assert!(
        matches!(&request.kind, RequestKind::Edit { paths, .. } if paths[0].ends_with("secret.txt")),
        "{request:?}"
    );
    run.allow(&request.id);
    let request = run.request();
    assert!(
        matches!(&request.kind, RequestKind::Edit { paths, .. } if paths.is_empty()),
        "{request:?}"
    );
    assert!(request.reason.contains("did not say which files"));
    run.allow(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);

    run.prompt("network");
    let request = run.request();
    assert_eq!(request.title, "Allow access to example.com?");
    assert!(
        matches!(&request.kind, RequestKind::Other { subject, .. } if subject == "WebFetch example.com")
    );
    run.allow(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);
}

fn codex_is_told_about_rules_folders_and_the_model() {
    let mut run = start(agent(Backend::Codex, "codex"), |spec| {
        spec.model = None;
        spec.extra = vec!["/other".into()];
        rule(spec, Effect::Deny, "Tool(mcp__known__drop)");
        rule(spec, Effect::Ask, "Tool(mcp__known__send)");
        rule(spec, Effect::Deny, "Tool(mcp__unknown__*)");
        rule(spec, Effect::Deny, "Read(secret/**)");
    });
    run.prompt("told");
    assert_eq!(run.end(), TurnEnd::Completed);
    let told: Value = serde_json::from_str(&run.text()).unwrap();
    assert_eq!(told["turn"]["model"], "m");
    assert_eq!(
        told["turn"]["sandboxPolicy"]["writableRoots"],
        json!(["/other"])
    );
    let config = json!({
        "mcp_servers.known.disabled_tools": ["drop"],
        "mcp_servers.known.tools.send.approval_mode": "prompt",
    });
    assert_eq!(told["config"], config);
    assert!(
        run.notices().contains("Read(secret/**)"),
        "{}",
        run.notices()
    );
    let models = run.seen.iter().find_map(|e| match e {
        Event::Models { models, .. } => Some(models.len()),
        _ => None,
    });
    assert_eq!(models, Some(2), "both pages of the list");
}

// ---- ACP ----

/// What the agent says about a call decides which rules it falls under. A title is not enough.
fn acp_titles_allow_nothing() {
    let mut run = start(agent(Backend::Acp, "acp"), |spec| {
        rule(spec, Effect::Deny, "Exec(git push*)");
        rule(spec, Effect::Deny, "Read(secret/**)");
    });
    run.prompt("title only");
    let request = run.request();
    assert!(
        matches!(&request.kind, RequestKind::Other { subject, detail } if subject.is_empty() && detail == "ls"),
        "{request:?}"
    );
    assert_eq!(request.options.len(), 3, "the agent's own answers");
    run.allow(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(run.text().contains("picked yes-once"), "{}", run.text());

    run.prompt("fetch");
    let request = run.request();
    assert!(
        matches!(&request.kind, RequestKind::Other { subject, .. } if subject == "WebFetch example.com"),
        "{request:?}"
    );
    assert_eq!(request.title, "Read a page from example.com?");
    run.allow(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);

    // Nobody is asked about these: a rule already says no.
    for prompt in ["forbidden title", "several files"] {
        run.seen.clear();
        run.prompt(prompt);
        assert_eq!(run.end(), TurnEnd::Completed);
        assert!(run.text().contains("picked no"), "{prompt}: {}", run.text());
    }
}

fn acp_files_ask_first() {
    let mut run = start(agent(Backend::Acp, "acp"), |spec| {
        rule(spec, Effect::Ask, "Edit(careful.txt)");
    });
    for (prompt, twice) in [("write .git/hooks/x", true), ("write careful.txt", false)] {
        run.prompt(prompt);
        let request = run.request();
        assert!(
            matches!(&request.kind, RequestKind::Edit { paths, .. } if paths.len() == 1),
            "{request:?}"
        );
        if twice {
            // The second time within the turn needs no answer.
            run.allow(&request.id);
        } else {
            run.send(Command::Answer {
                request: request.id,
                answer: Answer::Deny { feedback: None },
            });
            let again = run.request();
            run.allow(&again.id);
        }
        assert_eq!(run.end(), TurnEnd::Completed);
    }
    assert_eq!(run.text(), "ok ok -32603 ok ");
    run.prompt("read missing.txt");
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(run.text().ends_with("-32002 -32002 "), "{}", run.text());
}

fn acp_sign_in_in_the_middle() {
    let mut run = start(agent(Backend::Acp, "acp"), |_| {});
    run.prompt("needs sign-in");
    let request = run.request();
    assert_eq!(request.title, "Sign in to Fake");
    run.send(Command::SetAgentMode("yolo".into()));
    run.send(Command::Answer {
        request: request.id,
        answer: Answer::Option("web".into()),
    });
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(
        run.text().contains("signed in, mode default"),
        "{}",
        run.text()
    );
    run.prompt("mode");
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(run.text().ends_with("mode yolo"), "{}", run.text());

    let mut run = start(agent(Backend::Acp, "acp"), |_| {});
    run.prompt("needs sign-in");
    run.request();
    run.send(Command::Interrupt);
    assert_eq!(run.end(), TurnEnd::Interrupted);
}

fn acp_terminal_sign_in() {
    let mut run = start(agent(Backend::Acp, "acp"), |_| {});
    run.prompt("needs terminal");
    let request = run.request();
    run.send(Command::Answer {
        request: request.id,
        answer: Answer::Option("terminal".into()),
    });
    let request = run.request();
    assert!(
        matches!(&request.kind, RequestKind::Command { command, .. }
            if command.starts_with("TERM_ONLY=1 ") && command.ends_with(" 'log in'")),
        "{request:?}"
    );
    run.send(Command::Answer {
        request: request.id,
        answer: Answer::Option("done".into()),
    });
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(run.text().contains("signed in"), "{}", run.text());
}

fn acp_links_pictures_and_titles() {
    let mut run = start(agent(Backend::Acp, "acp"), |_| {});
    std::fs::write(run.dir.path().join("work/plan.md"), "").unwrap();
    run.prompt("see @plan.md, @plan.md and @nothing.md");
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(run.text().contains("1 links, plan.md"), "{}", run.text());

    run.prompt("show");
    assert_eq!(run.end(), TurnEnd::Completed);
    let text = run.text();
    assert!(
        text.contains("[The docs](<https://example.com/a>)"),
        "{text}"
    );
    let picture = text.split("![picture](<").nth(1).unwrap();
    let picture = picture.split(">)").next().unwrap();
    assert_eq!(std::fs::read(picture).unwrap(), b"picture");

    run.send(Command::SetTitle("My work".into()));
    run.prompt("title");
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(run.text().contains("called My work"), "{}", run.text());

    // The agent takes its question back, so nobody has to answer it.
    run.prompt("withdraw");
    let request = run.request();
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(run.text().contains("taken back -32800"), "{}", run.text());
    let closed = |e: &Event| matches!(e, Event::RequestClosed { id } if *id == request.id);
    assert!(run.seen.iter().any(closed));

    run.send(Command::Shutdown);
    assert_eq!(run.stopped(), None);
    assert!(
        run.dir.path().join("work/closed").is_file(),
        "session/close"
    );
}

fn acp_forms_options_and_plans() {
    let mut run = start(agent(Backend::Acp, "acp"), |spec| {
        spec.agent_options.insert("web".into(), "true".into());
    });
    run.prompt("form");
    let request = run.request();
    assert!(
        matches!(&request.kind, RequestKind::Questions { questions } if questions.len() == 1),
        "{request:?}"
    );
    run.send(Command::Answer {
        request: request.id,
        answer: Answer::Questions(vec![vec!["Red".into()]]),
    });
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(
        run.text()
            .contains(r#"{"action":"accept","content":{"color":"Red"}}"#),
        "{}",
        run.text()
    );
    let web = run.seen.iter().rev().find_map(|e| match e {
        Event::AgentOptions { options } => options.iter().find(|o| o.id == "web").cloned(),
        _ => None,
    });
    assert_eq!(web.unwrap().value, "true", "kept from before");

    run.prompt("plans");
    assert_eq!(run.end(), TurnEnd::Completed);
    let plans = run.seen.iter().filter_map(|e| match e {
        Event::Plan { entries } => {
            Some(entries.iter().map(|e| e.text.as_str()).collect::<Vec<_>>())
        }
        _ => None,
    });
    assert_eq!(
        plans.collect::<Vec<_>>(),
        [vec!["one"], vec!["one", "two"], vec!["two"]]
    );
    assert!(
        run.notices().contains("Slow\nThe server is busy."),
        "{}",
        run.notices()
    );

    run.prompt("fail");
    assert!(matches!(run.end(), TurnEnd::Failed(error) if error.contains("overloaded")));
    assert_eq!(run.tools().last().unwrap().status, ToolStatus::Failed);
}

fn acp_a_refused_model_is_not_kept() {
    let mut run = start(agent(Backend::Acp, "acp"), |_| {});
    run.prompt("hi");
    assert_eq!(run.end(), TurnEnd::Completed);
    // Neither is taken, so what was in effect before both stays.
    run.send(Command::SetModel("bad".into()));
    run.send(Command::SetModel("worse".into()));
    loop {
        if let Event::ModelRefused { current } = run.next() {
            assert_eq!(current.as_deref(), Some("m"));
            break;
        }
    }
}

fn acp_replay_still_sets_options() {
    let mut run = start(agent(Backend::Acp, "acp"), |spec| {
        spec.resume = Some("known".into())
    });
    run.prompt("hi");
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(!run.text().contains("old words"), "{}", run.text());
    let commands = run.seen.iter().find_map(|e| match e {
        Event::Commands { commands } => Some(commands.len()),
        _ => None,
    });
    assert_eq!(commands, Some(1));
}

fn acp_permission_allow_and_cancel() {
    let mut run = start(agent(Backend::Acp, "acp"), |_| {});
    run.prompt("run");
    let request = run.request();
    assert!(
        matches!(&request.kind, RequestKind::Command { command, .. } if command == "make test"),
        "{request:?}"
    );
    assert!(request.options.is_empty(), "yes/no is enough here");
    run.allow(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(run.text().contains("picked yes-once"), "{}", run.text());
    assert!(
        run.seen
            .iter()
            .any(|e| matches!(e, Event::AgentModes { current: Some(c), .. } if c == "default"))
    );

    run.prompt("run");
    run.request();
    run.send(Command::Interrupt);
    assert_eq!(run.end(), TurnEnd::Interrupted);
    assert!(run.text().contains("picked cancelled"), "{}", run.text());

    run.prompt("run");
    let request = run.request();
    run.send(Command::Answer {
        request: request.id,
        answer: Answer::Deny { feedback: None },
    });
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(run.text().contains("picked no"), "{}", run.text());
    let last = run.seen.iter().rev().find_map(|e| match e {
        Event::Item(Item {
            body: Body::Tool(tool),
            ..
        }) => Some(tool.status),
        _ => None,
    });
    assert_eq!(last, Some(ToolStatus::Declined));

    run.prompt("files");
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(
        run.text().contains("inside ok, outside refused"),
        "{}",
        run.text()
    );
}

fn any_agent_can_use_the_browser() {
    let mut run = start(agent(Backend::Acp, "acp"), |spec| {
        let nothing = Some("/nonexistent".into());
        spec.browser = Some(debil_core::browser::Hub::new(
            "/nonexistent".into(),
            nothing,
        ));
        let deny = Rule {
            effect: Effect::Deny,
            pattern: "BrowserTab(bad.example)".into(),
        };
        spec.rules.add(&spec.project, deny).unwrap();
    });
    run.prompt("browse");
    let request = run.request();
    assert_eq!(request.title, "Use the browser on good.example?");
    run.send(Command::Answer {
        request: request.id,
        answer: Answer::Deny {
            feedback: Some("not now".into()),
        },
    });
    let request = run.request();
    run.allow(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);
    let text = run.text();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "tools: browser");
    assert_eq!(lines[1], "No tab is open.");
    assert!(lines[2].contains("forbids"), "{text}");
    assert_eq!(lines[3], "The user declined this and said: not now");
    // Allowed, but there is no such browser program.
    assert_eq!(lines.len(), 5, "{text}");
    assert!(!lines[4].contains("declined"), "{text}");
    let closed = |e: &&Event| matches!(e, Event::RequestClosed { .. });
    assert_eq!(run.seen.iter().filter(closed).count(), 2);
}

fn any_agent_can_use_a_terminal_app() {
    let mut run = start(agent(Backend::Acp, "acp"), |spec| {
        spec.terminal_app = Some(debil_core::tui::Hub::new());
        rule(spec, Effect::Deny, "Exec(rm)");
    });
    run.prompt("app");
    let request = run.request();
    assert_eq!(request.title, "Run this command?");
    assert!(matches!(&request.kind, RequestKind::Command { command, .. } if command == "cat"));
    run.allow(&request.id);
    let request = run.request();
    assert_eq!(request.title, "Type into the terminal app?");
    assert_eq!(debil_core::rules::Subject::of(&request).unwrap().patterns(run.dir.path()), ["Tool(TerminalApp cat)"]);
    run.deny(&request.id);
    let request = run.request();
    run.allow(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);
    let text = run.text();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 8, "{text}");
    assert_eq!(lines[1], "No program was started here. Use start.");
    assert!(lines[2].contains("forbids"), "{text}");
    assert!(lines[3].contains("cat, 80 × 24. Runs"), "{text}");
    assert!(lines[4].contains("declined"), "{text}");
    assert!(lines[5].contains("again") && !lines[5].contains("hello"), "{text}");
    assert!(lines[6].contains("forbids"), "{text}");
    assert!(lines[7].contains("Stopped"), "{text}");
}

fn openai_terminal_app_asks_like_a_command() {
    let app = |args: &str| call(debil_core::tui::NAME, args);
    let (agent, bodies) = server(vec![
        app(r#"{"action":"start","command":"cat"}"#),
        app(r#"{"action":"start","command":"cat"}"#),
        app(r#"{"action":"keys","keys":["a","Enter"]}"#),
        app(r#"{"action":"type","text":"x; sudo y\n"}"#),
        app(r#"{"action":"type","text":"make it\n"}"#),
        app(r#"{"action":"keys","keys":["Up","Enter"]}"#),
        app(r#"{"action":"start","command":"sh"}"#),
        app(r#"{"action":"type","text":"touch made\n"}"#),
        app(r#"{"action":"read"}"#),
        app(r#"{"action":"keys","keys":["Enter"]}"#),
        say("Done"),
    ]);
    let hub = debil_core::tui::Hub::new();
    let shared = hub.clone();
    let mut run = start(agent, |spec| spec.terminal_app = Some(shared));
    run.rule(Effect::Deny, "Exec(sudo)");
    run.rule(Effect::Ask, "Exec(make)");
    run.prompt("go");
    let request = run.request();
    assert!(matches!(&request.kind, RequestKind::Command { command, .. } if command == "cat"));
    run.deny(&request.id);
    let request = run.request();
    assert!(hub.look("s").is_none(), "nothing runs after a no");
    run.allow(&request.id);
    let request = run.request();
    assert_eq!(request.title, "Type into the terminal app?");
    assert!(matches!(&request.kind, RequestKind::Other { detail, .. } if detail == "cat\nPress a Enter"));
    run.rule(Effect::Allow, "Tool(TerminalApp cat)");
    run.allow(&request.id);
    // The rule for the app lets it type, but not this command.
    let request = run.request();
    assert!(matches!(&request.kind, RequestKind::Other { subject, detail } if subject.is_empty() && detail.contains("make it")));
    run.allow(&request.id);
    // Nobody knows what the first key brought back.
    let request = run.request();
    assert!(matches!(&request.kind, RequestKind::Other { subject, detail } if subject.is_empty() && detail.contains("Up Enter")));
    run.allow(&request.id);
    let request = run.request();
    assert!(matches!(&request.kind, RequestKind::Command { command, .. } if command == "sh"));
    run.allow(&request.id);
    loop {
        match run.next() {
            Event::TurnEnded { .. } => break,
            Event::Request(request) => panic!("asked for what a shell refuses: {request:?}"),
            _ => {}
        }
    }
    assert!(!run.dir.path().join("work/made").exists());
    let said: Vec<String> = bodies.try_iter().map(|body| ends(&body).1).collect();
    assert!(said[1].contains("declined"), "{}", said[1]);
    assert!(said[2].contains("cat, 80 × 24. Runs"), "{}", said[2]);
    assert!(said[3].contains("  2 a\n"), "{}", said[3]);
    assert!(said[4].contains("forbids"), "{}", said[4]);
    assert!(said[8].contains("This is a shell"), "{}", said[8]);
    assert!(said[9].contains("sh, 80 × 24. Runs"), "{}", said[9]);
}

fn openai_terminal_app_in_the_sandbox() {
    if sandbox::problem(sandbox::Level::Offline).is_some() {
        return;
    }
    let app = |args: &str| call(debil_core::tui::NAME, args);
    let (mut agent, bodies) = server(vec![
        app(r#"{"action":"start","command":"touch in.txt; touch ../out.txt"}"#),
        app(r#"{"action":"start","command":"touch ../out.txt; tty","outside_sandbox":true}"#),
        say("Done"),
    ]);
    agent.sandbox = sandbox::Level::Offline;
    let mut run = start(agent, |spec| spec.terminal_app = Some(debil_core::tui::Hub::new()));
    run.prompt("go");
    let request = run.request();
    assert_eq!(request.title, "Run this command?", "it stays open, so it is never free");
    run.allow(&request.id);
    let request = run.request();
    assert_eq!(request.title, "Run this command outside the sandbox?");
    let place = run.dir.path().to_owned();
    assert!(place.join("work/in.txt").exists() && !place.join("out.txt").exists());
    run.allow(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(place.join("out.txt").exists());
    let said: Vec<String> = bodies.try_iter().map(|body| ends(&body).1).collect();
    assert!(said[1].contains("This ran in the sandbox"), "{}", said[1]);
    assert!(said[2].contains("/dev/pts/"), "{}", said[2]);
}

/// No model decides about keys, nor about a program that stays open in the sandbox.
fn openai_terminal_app_in_smart_mode() {
    let app = |args: &str| call(debil_core::tui::NAME, args);
    for level in [sandbox::Level::Off, sandbox::Level::Offline] {
        if level != sandbox::Level::Off && !sandbox::blocks_all() {
            continue;
        }
        let (mut agent, _bodies) = server(vec![
            app(r#"{"action":"start","command":"cat"}"#),
            app(r#"{"action":"keys","keys":["a"]}"#),
            say("Done"),
        ]);
        agent.sandbox = level;
        let mut run = start(agent, |spec| {
            spec.mode = Mode::Smart;
            spec.terminal_app = Some(debil_core::tui::Hub::new());
        });
        run.prompt("go");
        if level != sandbox::Level::Off {
            let request = run.request();
            assert_eq!(request.title, "Run this command?");
            run.allow(&request.id);
        }
        let request = run.request();
        assert_eq!(request.title, "Type into the terminal app?");
        run.allow(&request.id);
        assert_eq!(run.end(), TurnEnd::Completed);
    }
}

fn every_agent_works_in_all_folders() {
    let other = tempfile::tempdir().unwrap();
    let dir = other.path().canonicalize().unwrap();
    let name = dir.display().to_string();
    for (backend, kind) in [
        (Backend::Claude, "claude"),
        (Backend::Codex, "codex"),
        (Backend::Acp, "acp"),
    ] {
        let mut run = start(agent(backend, kind), |spec| spec.extra = vec![dir.clone()]);
        run.prompt("folders");
        assert_eq!(run.end(), TurnEnd::Completed);
        assert!(run.text().contains(&name), "{kind}: {}", run.text());
    }
    assert!(dir.join("acp.txt").exists(), "written for the ACP agent");

    let args = json!({ "path": dir.join("a.txt"), "content": "x" }).to_string();
    let (agent, bodies) = server(vec![call("write_file", &args), say("Done")]);
    let mut run = start(agent, |spec| spec.extra = vec![dir.clone()]);
    run.prompt("write it");
    // Nobody is asked, as for the session's own folder.
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(dir.join("a.txt").exists());
    let first = bodies.recv().unwrap()["messages"][0].to_string();
    assert!(first.contains(&name), "{first}");
}

fn effort_and_speed_reach_the_agent() {
    let high = Tuning {
        effort: Some("high".into()),
        fast: true,
    };
    let last = |run: &mut Run, tuning: &Tuning| {
        run.send(Command::SetTuning(tuning.clone()));
        run.seen.clear();
        run.prompt("tuning");
        assert_eq!(run.end(), TurnEnd::Completed);
        run.text()
    };
    let mut run = start(agent(Backend::Claude, "claude"), |_| {});
    assert_eq!(last(&mut run, &high), "--effort=high true");
    // It only takes these when it starts.
    assert_eq!(last(&mut run, &Tuning::default()), "null");

    let mut run = start(agent(Backend::Codex, "codex"), |_| {});
    assert_eq!(last(&mut run, &Tuning::default()), "null null");
    assert_eq!(last(&mut run, &high), r#""high" "quick""#);
    assert_eq!(last(&mut run, &Tuning::default()), r#""medium" null"#);

    let (agent, bodies) = server(vec![say("one"), say("two")]);
    let mut run = start(agent, |_| {});
    last(&mut run, &high);
    last(&mut run, &Tuning::default());
    assert_eq!(bodies.recv().unwrap()["reasoning_effort"], "high");
    assert!(bodies.recv().unwrap().get("reasoning_effort").is_none());
}

const BROWSED: [&str; 4] = [
    r#"{"action":"list"}"#,
    r#"{"action":"open","url":"https://bad.example/x"}"#,
    r#"{"action":"open","url":"https://good.example"}"#,
    r#"{"action":"open","url":"https://good.example"}"#,
];

const APP: [&str; 7] = [
    r#"{"action":"read"}"#,
    r#"{"action":"start","command":"rm -rf x"}"#,
    r#"{"action":"start","command":"cat"}"#,
    r#"{"action":"type","text":"hello"}"#,
    r#"{"action":"type","text":"again"}"#,
    r#"{"action":"type","text":"\nrm -rf x\n"}"#,
    r#"{"action":"stop"}"#,
];

/// What an agent does with the server it was given.
fn use_tool(server: &Value, name: &str, calls: &[&str]) -> String {
    let mut command = std::process::Command::new(server["command"].as_str().unwrap());
    for arg in server["args"].as_array().unwrap() {
        command.arg(arg.as_str().unwrap());
    }
    for pair in server["env"].as_array().unwrap() {
        command.env(
            pair["name"].as_str().unwrap(),
            pair["value"].as_str().unwrap(),
        );
    }
    let mut child = command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = std::io::BufReader::new(child.stdout.take().unwrap()).lines();
    let mut ask = |method: &str, params: Value| -> Value {
        writeln!(
            input,
            "{}",
            json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })
        )
        .unwrap();
        serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap()
    };
    ask("initialize", json!({ "protocolVersion": "2025-06-18" }));
    let tools = ask("tools/list", json!({}));
    let mut said = vec![format!(
        "tools: {}",
        tools["result"]["tools"][0]["name"].as_str().unwrap()
    )];
    for args in calls {
        let args: Value = serde_json::from_str(args).unwrap();
        let answer = ask(
            "tools/call",
            json!({ "name": name, "arguments": args }),
        );
        let text = answer["result"]["content"][0]["text"].as_str().unwrap();
        said.push(text.replace('\n', " "));
    }
    drop(input);
    assert!(child.wait().unwrap().success());
    said.join("\n")
}

fn acp_starts_over_when_loading_fails() {
    let mut run = start(agent(Backend::Acp, "acp"), |spec| {
        spec.resume = Some("missing".into())
    });
    run.prompt("hi");
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(
        run.seen
            .iter()
            .any(|e| matches!(e, Event::ProviderSession { id } if id == "acp-1"))
    );
}

/// What the fake agent sends has to be real ACP, or the tests above prove nothing.
fn acp_messages_match_the_schema() {
    for frame in acp_turn("s") {
        match frame["method"].as_str().unwrap() {
            "session/update" => drop(
                serde_json::from_value::<acp::SessionNotification>(frame["params"].clone())
                    .unwrap(),
            ),
            _ => drop(
                serde_json::from_value::<acp::RequestPermissionRequest>(frame["params"].clone())
                    .unwrap(),
            ),
        }
    }
}

// ---- OpenAI-compatible ----

/// Serves one scripted answer per request and keeps the request bodies.
fn server(answers: Vec<String>) -> (Agent, std::sync::mpsc::Receiver<Value>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for answer in answers {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                if line.trim().is_empty() {
                    break;
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let _ = tx.send(serde_json::from_slice(&body).unwrap_or_default());
            let mut stream = stream;
            // Small pieces, so nothing relies on a line arriving whole.
            for piece in answer.as_bytes().chunks(7) {
                let _ = stream.write_all(piece);
                let _ = stream.flush();
            }
            if answer.contains("hold-open") {
                std::thread::sleep(Duration::from_secs(20));
            }
        }
    });
    let agent = Agent {
        name: "Mock".into(),
        backend: Backend::OpenAi,
        base_url: format!("http://{address}/v1"),
        api_key: Some("sk-secret-key".into()),
        ..Agent::default()
    };
    (agent, rx)
}

fn sse(chunks: &[Value]) -> String {
    let mut out = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n"
        .to_string();
    for chunk in chunks {
        out.push_str(&format!("data: {chunk}\n\n"));
    }
    out + "data: [DONE]\n\n"
}

fn say(text: &str) -> String {
    sse(&[
        json!({ "choices": [{ "delta": { "content": text } }] }),
        json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }] }),
        json!({ "choices": [], "usage": { "prompt_tokens": 100, "completion_tokens": 5 } }),
    ])
}

fn call(name: &str, arguments: &str) -> String {
    let (head, tail) = arguments.split_at(arguments.len() / 2);
    sse(&[
        json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "id": "c1", "function": { "name": name, "arguments": head } }] } }] }),
        json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "function": { "arguments": tail } }] } }] }),
        json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] }),
    ])
}

fn failure(status: &str, body: Value) -> String {
    let body = body.to_string();
    format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nretry-after: 0\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn openai_tool_loop() {
    let (agent, bodies) = server(vec![
        call("write_file", r#"{"path":"a.txt","content":"one\ntwo\n"}"#),
        call(
            "bash",
            r#"{"command":"cat a.txt; printenv MOCK_KEY; exit 4"}"#,
        ),
        say("All done"),
        say("Again"),
    ]);
    let mut run = start(agent, |_| {});
    run.prompt("write it");
    let request = run.request();
    assert!(
        matches!(&request.kind, RequestKind::Command { command, .. } if command.starts_with("cat"))
    );
    run.allow(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);
    assert_eq!(
        std::fs::read_to_string(run.dir.path().join("work/a.txt")).unwrap(),
        "one\ntwo\n"
    );
    let tools = run.tools();
    assert!(tools[1].diff.contains("+two") || tools[0].diff.contains("+two"));
    assert_eq!(run.text(), "All done");
    bodies.recv().unwrap();
    bodies.recv().unwrap();
    let last = bodies.recv().unwrap();
    let result = last["messages"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(result["role"], "tool");
    assert!(
        result["content"]
            .as_str()
            .unwrap()
            .starts_with("exit code 4\none\ntwo"),
        "{result}"
    );

    // The context file carries the conversation into a new process.
    let saved: Value =
        serde_json::from_slice(&std::fs::read(run.dir.path().join("context.json")).unwrap())
            .unwrap();
    assert_eq!(saved.as_array().unwrap().len(), 6);
    run.prompt("again");
    run.end();
    assert_eq!(
        bodies.recv().unwrap()["messages"].as_array().unwrap().len(),
        8
    );
}

fn openai_commands_in_a_sandbox() {
    if !sandbox::blocks_all() {
        return;
    }
    let (mut agent, bodies) = server(vec![
        call(
            "bash",
            r#"{"command":"echo in > a.txt; echo out > ../b.txt"}"#,
        ),
        call(
            "bash",
            r#"{"command":"echo out > ../b.txt","outside_sandbox":true}"#,
        ),
        call("bash", r#"{"command":"cat .env"}"#),
        say("Done"),
    ]);
    agent.sandbox = sandbox::Level::Offline;
    let mut run = start(agent, |_| {});
    run.prompt("write");
    // The first one did not ask.
    let request = run.request();
    assert_eq!(request.title, "Run this command outside the sandbox?");
    let place = run.dir.path().to_owned();
    assert!(place.join("work/a.txt").exists() && !place.join("b.txt").exists());
    run.allow(&request.id);
    let request = run.request();
    assert_eq!(request.title, "Run this command?", "secrets are asked for");
    assert!(place.join("b.txt").exists());
    run.allow(&request.id);
    run.end();
    let first = bodies.recv().unwrap();
    assert!(first["tools"].to_string().contains("outside_sandbox"));
    let second = bodies.recv().unwrap()["messages"].to_string();
    assert!(second.contains("ran in the sandbox"), "{second}");
}

impl Run {
    fn rule(&self, effect: Effect, pattern: &str) {
        let rule = Rule::parse(effect, pattern).unwrap();
        self.rules.add(&self.dir.path().join("work"), rule).unwrap();
    }

    fn deny(&self, id: &str) {
        self.send(Command::Answer {
            request: id.into(),
            answer: Answer::Deny { feedback: None },
        });
    }
}

fn openai_leaves_the_sandbox_by_rule() {
    if sandbox::problem(sandbox::Level::Files).is_some() {
        return;
    }
    let (mut agent, bodies) = server(vec![
        call("bash", r#"{"command":"touch ../a","outside_sandbox":true}"#),
        call("bash", r#"{"command":"touch ../b"}"#),
        call("bash", r#"{"command":"touch ../c","outside_sandbox":true}"#),
        say("Done"),
    ]);
    agent.sandbox = sandbox::Level::Files;
    let mut run = start(agent, |spec| spec.mode = Mode::Bypass);
    run.rule(Effect::Allow, "Exec(touch)");
    run.rule(Effect::Allow, "Outside(touch ../b)");
    run.rule(Effect::Deny, "Outside(touch ../c)");
    run.prompt("go");
    // Neither the mode nor the rule for the command is about the sandbox.
    let request = run.request();
    assert!(
        matches!(&request.kind, RequestKind::Outside { command, .. } if command == "touch ../a")
    );
    run.deny(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);
    let there = |name: &str| run.dir.path().join(name).exists();
    assert_eq!(["a", "b", "c"].map(there), [false, true, false]);
    let last = bodies.try_iter().last().unwrap();
    assert!(
        ends(&last)
            .1
            .contains("A rule set by the user keeps it there")
    );
}

fn openai_sandbox_keeps_settings_and_secrets() {
    if !sandbox::blocks_all() {
        return;
    }
    let (mut agent, bodies) = server(vec![
        call(
            "bash",
            r#"{"command":"git config user.name x && echo 'touch y' > .git/hooks/pre-commit"}"#,
        ),
        call("bash", r#"{"command":"git config user.name z"}"#),
        call("bash", r#"{"command":"cat ../sec*/key; cat ../open/key"}"#),
        call("bash", r#"{"command":"cat < ../secret/key"}"#),
        say("Done"),
    ]);
    agent.sandbox = sandbox::Level::Offline;
    let mut run = start(agent, |_| {});
    let work = run.dir.path().join("work");
    let git = std::process::Command::new("git")
        .arg("init")
        .arg("-q")
        .arg(&work)
        .status();
    assert!(git.unwrap().success());
    for name in ["secret", "open"] {
        std::fs::create_dir(run.dir.path().join(name)).unwrap();
        std::fs::write(
            run.dir.path().join(name).join("key"),
            format!("{name}-text"),
        )
        .unwrap();
    }
    let secret = run.dir.path().join("secret");
    run.rule(Effect::Deny, &format!("Read({}/**)", secret.display()));
    run.prompt("go");
    let request = run.request();
    assert_eq!(request.title, "Keep the settings this command changed?");
    assert!(
        matches!(&request.kind, RequestKind::Edit { paths, diff } if paths.len() == 1 && diff.contains("touch y")),
        "{request:?}"
    );
    run.deny(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(!work.join(".git/hooks/pre-commit").exists());
    let all: Vec<Value> = bodies.try_iter().collect();
    assert!(ends(&all[1]).1.contains("did not want these files changed"));
    let read = ends(&all[3]).1;
    assert!(
        read.contains("open-text") && !read.contains("secret-text"),
        "{read}"
    );
    assert!(ends(&all[4]).1.contains("forbids"), "{}", ends(&all[4]).1);
}

fn openai_asks_for_secret_and_control_files() {
    let (agent, bodies) = server(vec![
        call("grep", r#"{"pattern":"TOKEN"}"#),
        call("read_file", r#"{"path":".env"}"#),
        call(
            "write_file",
            r#"{"path":".git/config","content":"[core]\nfsmonitor = x"}"#,
        ),
        call("grep", r#"{"pattern":"port","path":"config/a.yml"}"#),
        say("Done"),
    ]);
    let mut run = start(agent, |spec| spec.mode = Mode::Smart);
    write(run.dir.path(), ".env", "TOKEN=1");
    write(run.dir.path(), "a.rs", "use TOKEN;");
    write(run.dir.path(), "config/a.yml", "port: 1");
    run.rule(Effect::Ask, "Read(config/**)");
    run.prompt("go");
    for title in ["Read .env?", "Edit .git/config?"] {
        let request = run.request();
        assert_eq!(request.title, title);
        assert!(!request.reason.is_empty());
        run.deny(&request.id);
    }
    let request = run.request();
    run.allow(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(!run.dir.path().join("work/.git/config").exists());
    let all: Vec<Value> = bodies.try_iter().collect();
    let found = ends(&all[1]).1;
    assert!(
        found.contains("a.rs:1") && !found.contains("TOKEN=1"),
        "{found}"
    );
    assert!(found.contains("2 files were not searched"), "{found}");
    assert!(ends(&all[4]).1.contains("port: 1"), "{}", ends(&all[4]).1);
}

fn openai_deletes_a_file() {
    let (agent, _bodies) = server(vec![
        call("delete_file", r#"{"path":"a.txt"}"#),
        call("delete_file", r#"{"path":"../b.txt"}"#),
        say("Done"),
    ]);
    let mut run = start(agent, |_| {});
    write(run.dir.path(), "a.txt", "one");
    std::fs::write(run.dir.path().join("b.txt"), "two").unwrap();
    run.prompt("go");
    let request = run.request();
    assert_eq!(request.title, "Delete ../b.txt?");
    assert!(!run.dir.path().join("work/a.txt").exists());
    run.deny(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(run.dir.path().join("b.txt").exists());
    assert!(run.tools().iter().any(|t| t.diff.contains("-one")));
}

fn openai_question_that_stood_open() {
    let edit = r#"{"path":"a.txt","old_string":"one","new_string":"two"}"#;
    let (agent, bodies) = server(vec![
        call("edit_file", edit),
        call("bash", r#"{"command":"ls"}"#),
        say("Done"),
    ]);
    let mut run = start(agent, |_| {});
    write(run.dir.path(), "a.txt", "one");
    run.rule(Effect::Ask, "Edit(a.txt)");
    run.prompt("go");
    let request = run.request();
    write(run.dir.path(), "a.txt", "one, and more of mine");
    run.allow(&request.id);
    // An empty command is for the model to mend and not the end of the turn.
    let request = run.request();
    run.send(Command::Answer {
        request: request.id,
        answer: Answer::Allow {
            command: Some(" ".into()),
        },
    });
    assert_eq!(run.end(), TurnEnd::Completed);
    let text = std::fs::read_to_string(run.dir.path().join("work/a.txt")).unwrap();
    assert_eq!(text, "one, and more of mine");
    let all: Vec<Value> = bodies.try_iter().collect();
    assert!(ends(&all[1]).1.contains("changed meanwhile"));
    assert!(ends(&all[2]).1.contains("is empty"));
}

fn openai_denied_rule_and_broken_calls() {
    let broken = || call("write_file", r#"{"path":"a.txt","#);
    let (agent, bodies) = server(vec![
        call("write_file", r#"{"path":"keep.txt","content":"x"}"#),
        call("write_file", r#"{"path":"../out.txt","content":"x"}"#),
        broken(),
        call("no_such_tool", "{}"),
        broken(),
    ]);
    let mut run = start(agent, |_| {});
    run.rule(Effect::Deny, "Edit(keep.txt)");
    run.prompt("go");
    let request = run.request();
    assert!(
        matches!(&request.kind, RequestKind::Edit { paths, .. } if paths[0].ends_with("/out.txt")),
        "{request:?}"
    );
    run.send(Command::Answer {
        request: request.id,
        answer: Answer::Deny {
            feedback: Some("not there".into()),
        },
    });
    let TurnEnd::Failed(error) = run.end() else {
        panic!()
    };
    assert!(error.contains("3 broken tool calls"), "{error}");
    assert!(
        !run.dir.path().join("work/keep.txt").exists() && !run.dir.path().join("out.txt").exists()
    );
    let all: Vec<Value> = bodies.try_iter().collect();
    assert!(all[2].to_string().contains("not there") && all[1].to_string().contains("forbids"));
}

fn openai_asks_before_it_reads_what_git_ignores() {
    let read = || call("read_file", r#"{"path":"key.txt"}"#);
    let find = r#"{"pattern":"hunter","path":"key.txt"}"#;
    for asks in [true, false] {
        let (mut agent, bodies) = server(vec![read(), call("grep", find), say("ok")]);
        agent.ask_ignored = asks;
        let mut run = start(agent, |_| {});
        write(run.dir.path(), ".gitignore", "key.txt\n");
        write(run.dir.path(), "key.txt", "hunter2");
        run.prompt("go");
        for _ in 0..if asks { 2 } else { 0 } {
            let request = run.request();
            assert!(matches!(request.kind, RequestKind::Read { .. }));
            run.send(Command::Answer {
                request: request.id,
                answer: Answer::Deny { feedback: None },
            });
        }
        assert_eq!(run.end(), TurnEnd::Completed);
        let all: Vec<Value> = bodies.try_iter().collect();
        assert_eq!(all[2].to_string().contains("hunter2"), !asks, "{all:#?}");
    }
}

fn write(run_dir: &std::path::Path, path: &str, text: &str) {
    let path = run_dir.join("work").join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// The system prompt and the last message of a request.
fn ends(body: &Value) -> (String, String) {
    let messages = body["messages"].as_array().unwrap();
    let text = |m: &Value| match &m["content"] {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    (text(&messages[0]), text(messages.last().unwrap()))
}

fn openai_uses_skills_rules_and_memory() {
    let (agent, bodies) = server(vec![
        call("skill", r#"{"name":"greet","arguments":"Ann"}"#),
        call("read_file", r#"{"path":"src/a.rs"}"#),
        call("save_memory", r#"{"text":"Tests need a database."}"#),
        say("ok"),
    ]);
    let mut run = start(agent, |_| {});
    write(run.dir.path(), "AGENTS.md", "Always be brief.");
    write(run.dir.path(), "src/a.rs", "fn a() {}");
    write(
        run.dir.path(),
        ".devin/rules/rust.md",
        "---\ntrigger: glob\nglobs: \"**/*.rs\"\n---\nNo unwrap.",
    );
    write(
        run.dir.path(),
        ".devin/skills/greet/SKILL.md",
        "---\nname: greet\ndescription: Greets people\n---\nSay hello to $ARGUMENTS.",
    );
    run.prompt("go");
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<Value> = bodies.try_iter().collect();
    let (system, _) = ends(&all[0]);
    assert!(system.contains("Always be brief.") && system.contains("greet: Greets people"));
    assert!(
        !system.contains("No unwrap"),
        "it only counts for .rs files"
    );
    assert!(ends(&all[1]).1.contains("Say hello to Ann."));
    assert!(ends(&all[2]).1.contains("No unwrap."));
    let memory = std::fs::read_to_string(run.dir.path().join("memory.md")).unwrap();
    assert_eq!(memory, "- Tests need a database.\n");
    assert!(ends(&all[3]).0.contains("Tests need a database."));
}

fn openai_subagent_and_sidekick_work_below_their_card() {
    let (agent, bodies) = server(vec![
        call(
            "run_subagent",
            r#"{"profile":"explore","title":"Look","task":"find it"}"#,
        ),
        call("list_dir", "{}"),
        say("found it"),
        call("delegate", r#"{"title":"Build","task":"write x"}"#),
        call("write_file", r#"{"path":"x.txt","content":"x"}"#),
        say("written"),
        call("delegate", r#"{"title":"Again","task":"more"}"#),
        say("did more"),
        say("All good"),
    ]);
    let mut run = start(agent, |spec| {
        spec.agent.fast_model = Some("small".into());
        spec.team = Team::Fusion {
            lead: "big".into(),
            sidekick: "helper".into(),
        };
    });
    run.prompt("go");
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<Value> = bodies.try_iter().collect();
    let models: Vec<&str> = all.iter().map(|b| b["model"].as_str().unwrap()).collect();
    assert_eq!(
        models,
        [
            "big", "small", "small", "big", "helper", "helper", "big", "helper", "big"
        ]
    );
    let has = |body: &Value, tool: &str| body["tools"].to_string().contains(&format!("\"{tool}\""));
    assert!(!has(&all[1], "write_file"), "explore only reads");
    assert!(has(&all[4], "write_file") && !has(&all[4], "delegate"));
    assert!(ends(&all[3]).1.contains("found it"));
    assert!(
        all[7]["messages"].to_string().contains("write x"),
        "the sidekick remembers"
    );
    let below = run.seen.iter().any(|e| {
        matches!(e, Event::Item(item) if item.parent.is_some()
            && matches!(&item.body, Body::Tool(t) if t.title.contains("x.txt")))
    });
    assert!(below);
    assert!(run.dir.path().join("work/x.txt").exists());
}

fn openai_works_alone_when_told_to() {
    let (mut agent, bodies) = server(vec![
        call(
            "run_subagent",
            r#"{"profile":"explore","title":"Look","task":"find it"}"#,
        ),
        say("Done"),
    ]);
    agent.no_subagents = true;
    let mut run = start(agent, |_| {});
    run.prompt("go");
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<Value> = bodies.try_iter().collect();
    assert!(!all[0]["tools"].to_string().contains("run_subagent"));
    assert_eq!(all.len(), 2, "no subagent asked the model");
    assert!(all[1]["messages"].to_string().contains("switched off"));
}

fn openai_plan_is_approved_with_edits() {
    let (agent, bodies) = server(vec![
        call("bash", r#"{"command":"touch no"}"#),
        call("write_plan", r##"{"title":"T","content":"# T\n1. a"}"##),
        call("write_file", r#"{"path":"yes.txt","content":"y"}"#),
        say("done"),
    ]);
    let mut run = start(agent, |spec| spec.mode = Mode::Plan);
    run.prompt("plan it");
    let request = run.request();
    assert_eq!(
        request.kind,
        RequestKind::Plan {
            text: "# T\n1. a".into()
        }
    );
    run.send(Command::Answer {
        request: request.id,
        answer: Answer::Allow {
            command: Some("# T\n1. b".into()),
        },
    });
    assert_eq!(run.end(), TurnEnd::Completed);
    let work = run.dir.path().join("work");
    assert!(work.join("yes.txt").exists() && !work.join("no").exists());
    let all: Vec<Value> = bodies.try_iter().collect();
    let answer = ends(&all[2]).1;
    assert!(answer.contains("1. b") && answer.contains("edited"));
}

/// Not streamed, as for short questions.
fn plain(text: &str) -> String {
    failure(
        "200 OK",
        json!({ "choices": [{ "message": { "content": text } }] }),
    )
}

fn openai_smart_mode_asks_a_reviewer() {
    let (agent, bodies) = server(vec![
        call("bash", r#"{"command":"git status"}"#),
        call("bash", r#"{"command":"./tool one"}"#),
        plain("SAFE"),
        call("bash", r#"{"command":"./tool two"}"#),
        plain("ASK"),
        call("bash", r#"{"command":"rm -rf ~/x"}"#),
        say("done"),
    ]);
    let mut run = start(agent, |spec| {
        spec.mode = Mode::Smart;
        spec.agent.fast_model = Some("small".into());
    });
    run.prompt("go");
    for command in ["./tool two", "rm -rf ~/x"] {
        let request = run.request();
        assert!(
            matches!(&request.kind, RequestKind::Command { command: c, .. } if c == command),
            "{request:?}"
        );
        assert!(!request.reason.is_empty());
        run.send(Command::Answer {
            request: request.id,
            answer: Answer::Deny { feedback: None },
        });
    }
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<Value> = bodies.try_iter().collect();
    assert_eq!(all[2]["model"], "small");
    assert!(ends(&all[2]).1.contains("./tool one"));
}

/// A picture of one pixel.
fn dot() -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    let dot = image::DynamicImage::new_rgb8(1, 1);
    dot.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn openai_guidance_joins_the_turn_with_a_picture() {
    let (agent, bodies) = server(vec![
        call("bash", r#"{"command":"sleep 0.5"}"#),
        say("first"),
        say("second"),
    ]);
    let mut run = start(agent, |spec| spec.mode = Mode::Bypass);
    let picture = run.dir.path().join("p.png");
    std::fs::write(&picture, dot()).unwrap();
    run.prompt("go");
    bodies.recv().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    run.send(Command::Steer(Prompt {
        text: "use tabs".into(),
        images: vec![picture],
        ..Prompt::default()
    }));
    assert_eq!(run.end(), TurnEnd::Completed);
    let next = bodies.recv().unwrap();
    let last = ends(&next).1;
    assert!(
        last.contains("use tabs") && last.contains("data:image/png;base64,iVBOR"),
        "{last}"
    );
    assert_eq!(run.text(), "first");
}

fn openai_stop_keeps_guidance_for_the_next_turn() {
    let (agent, bodies) = server(vec![call("bash", r#"{"command":"sleep 30"}"#), say("next")]);
    let mut run = start(agent, |spec| spec.mode = Mode::Bypass);
    run.prompt("go");
    bodies.recv().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    run.send(Command::Steer("use tabs".into()));
    run.send(Command::Interrupt);
    assert_eq!(run.end(), TurnEnd::Interrupted);
    // Nothing is asked of the model until the next message.
    std::thread::sleep(Duration::from_millis(300));
    assert!(bodies.try_recv().is_err());
    run.prompt("now");
    assert_eq!(run.end(), TurnEnd::Completed);
    let next = bodies.recv().unwrap();
    assert!(next.to_string().contains("use tabs"));
    assert_eq!(ends(&next).1, "now");
}

fn openai_mcp_server_and_hooks() {
    let (agent, bodies) = server(vec![
        call("mcp__echo__say", r#"{"text":"hi"}"#),
        call("bash", r#"{"command":"forbidden"}"#),
        say("done"),
    ]);
    let mut run = start(agent, |_| {});
    let program = std::env::current_exe().unwrap();
    let config = json!({ "mcpServers": { "echo": {
        "command": program, "args": [], "env": { "FAKE_AGENT": "mcp" }
    } } });
    write(
        run.dir.path(),
        ".devin/mcp_config.json",
        &config.to_string(),
    );
    let hooks = json!({ "PreToolUse": [{ "matcher": "exec", "hooks": [
        { "type": "command", "command": "echo 'not today' >&2; exit 2" }
    ] }] });
    write(run.dir.path(), ".devin/hooks.v1.json", &hooks.to_string());
    run.prompt("go");
    let request = run.request();
    assert!(
        matches!(&request.kind, RequestKind::Other { subject, .. } if subject == "mcp__echo__say"),
        "{request:?}"
    );
    run.allow(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<Value> = bodies.try_iter().collect();
    assert!(ends(&all[1]).1.contains("echo: hi"), "{}", ends(&all[1]).1);
    assert!(ends(&all[2]).1.contains("not today"), "{}", ends(&all[2]).1);
}

/// A streamed answer that has reached the output limit.
fn cut(answer: String) -> String {
    let answer = answer.replace(r#""finish_reason":"stop""#, r#""finish_reason":"length""#);
    answer.replace(
        r#""finish_reason":"tool_calls""#,
        r#""finish_reason":"length""#,
    )
}

fn openai_condenses_within_one_turn() {
    let write = |n: usize| {
        let content = format!("{n}{}", "word ".repeat(600));
        let args = json!({ "path": format!("{n}.txt"), "content": content });
        call("write_file", &args.to_string())
    };
    let too_long = json!({ "error": { "message": "maximum context length is 1000 tokens" } });
    let (agent, bodies) = server(vec![
        write(1),
        write(2),
        write(3),
        failure("400 Bad Request", too_long.clone()),
        plain("They wrote files."),
        say("Done"),
    ]);
    let mut run = start(agent, |_| {});
    run.prompt("write three files");
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<Value> = bodies.try_iter().collect();
    let last = all.last().unwrap();
    let text = last["messages"].to_string();
    assert!(text.contains("They wrote files.") && text.contains("write three files"));
    assert!(!text.contains("1word"), "the first file is gone");
    let calls = last["messages"].as_array().unwrap().iter();
    let calls = calls
        .filter(|m| m["role"] == "assistant" && m["tool_calls"].is_array())
        .count();
    let results = last["messages"].as_array().unwrap().iter();
    assert_eq!(calls, results.filter(|m| m["role"] == "tool").count());
}

fn openai_goes_on_after_a_break_and_the_limit() {
    let broken = say("Half")
        .split("data: {\"choices\":[{\"delta\":{},")
        .next()
        .unwrap()
        .to_owned();
    let half = r#"{"path":"a.txt","content":"one"#;
    let (agent, bodies) = server(vec![
        broken,
        cut(call("write_file", half)),
        cut(say("First, ")),
        say("second."),
    ]);
    let mut run = start(agent, |_| {});
    run.prompt("go");
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<Value> = bodies.try_iter().collect();
    assert!(
        !all[1].to_string().contains("Half"),
        "it is asked again from the start"
    );
    assert!(
        ends(&all[2]).1.contains("smaller parts"),
        "{}",
        ends(&all[2]).1
    );
    assert!(ends(&all[3]).1.contains("Go on exactly where it stopped"));
    // What was half said is gone from the screen too.
    let emptied = run.seen.iter().any(|e| {
        matches!(e, Event::Item(Item { body: Body::Assistant { text }, .. }) if text.is_empty())
    });
    assert!(emptied);
}

fn openai_stops_when_nothing_changes() {
    let mut answers: Vec<String> = (0..110)
        .map(|n| {
            call(
                "write_file",
                &json!({ "path": format!("{n}"), "content": "" }).to_string(),
            )
        })
        .collect();
    answers.extend((0..40).map(|_| call("list_dir", r#"{"path":"none"}"#)));
    let (agent, bodies) = server(answers);
    let mut run = start(agent, |_| {});
    run.prompt("go");
    let TurnEnd::Failed(error) = run.end() else {
        panic!()
    };
    assert!(error.contains("without getting any further"), "{error}");
    let all: Vec<Value> = bodies.try_iter().collect();
    assert!((120..145).contains(&all.len()), "{}", all.len());
    assert!(ends(all.last().unwrap()).1.contains("Try something else"));
}

fn openai_adapts_to_what_a_model_takes() {
    let refuse = |text: &str| failure("400 Bad Request", json!({ "error": { "message": text } }));
    let (agent, bodies) = server(vec![
        refuse("This model does not support image input"),
        say("I see nothing"),
        refuse("Unsupported parameter: 'max_tokens'. Use 'max_completion_tokens' instead."),
        plain("They talked."),
        // Both calls say they are the first.
        sse(&[
            json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "id": "a", "function": { "name": "write_file", "arguments": "{\"path\":\"a\"," } }] } }] }),
            json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "function": { "arguments": "\"content\":\"\"}" } }] } }] }),
            json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "id": "b", "function": { "name": "write_file", "arguments": "{\"path\":\"b\"," } }] } }] }),
            json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "function": { "arguments": "\"content\":\"\"}" } }] } }] }),
            json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] }),
        ]),
        say("Done"),
    ]);
    let mut run = start(agent, |_| {});
    let picture = run.dir.path().join("p.png");
    std::fs::write(&picture, dot()).unwrap();
    run.send(Command::Prompt(Prompt {
        text: "look".into(),
        images: vec![picture],
        ..Prompt::default()
    }));
    assert_eq!(run.end(), TurnEnd::Completed);
    run.prompt("/compact");
    assert_eq!(run.end(), TurnEnd::Completed);
    run.prompt("two files");
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<Value> = bodies.try_iter().collect();
    assert!(all[0].to_string().contains("image_url") && !all[1].to_string().contains("image_url"));
    assert_eq!(all[3]["max_completion_tokens"], 6000);
    assert!(all[3]["max_tokens"].is_null());
    let there = |name: &str| run.dir.path().join("work").join(name).exists();
    assert!(there("a") && there("b"));
}

fn openai_one_subagent_is_stopped() {
    let (agent, bodies) = server(vec![
        call(
            "run_subagent",
            r#"{"profile":"general","title":"Wait","task":"wait"}"#,
        ),
        call("bash", r#"{"command":"sleep 30"}"#),
        call(
            "run_subagent",
            r#"{"profile":"explore","title":"Tell","task":"tell"}"#,
        ),
        cut(say("One, ")),
        say("two."),
        say("Went on"),
    ]);
    let mut run = start(agent, |_| {});
    run.prompt("go");
    let request = run.request();
    assert!(request.reason.contains("subagent general"), "{request:?}");
    run.allow(&request.id);
    let tasks = run.seen.iter().find_map(|e| match e {
        Event::Tasks { tasks } => tasks.first().cloned(),
        _ => None,
    });
    std::thread::sleep(Duration::from_millis(100));
    run.send(Command::StopTask("another".into()));
    run.send(Command::StopTask(tasks.unwrap().id));
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(run.text().ends_with("Went on"));
    let all: Vec<Value> = bodies.try_iter().collect();
    let told = ends(&all[5]).1;
    assert!(told.ends_with("\n\nOne, two."), "a report in two parts: {told}");
    assert!(!all[1]["tools"].to_string().contains("update_plan"));
    assert!(ends(&all[2]).1.contains("The user stopped this subagent"));
    assert!(run.seen.contains(&Event::Tasks { tasks: vec![] }));
}

/// One answer after the other for each conversation, known by its first message. All at the
/// same time. The first answers wait until so many conversations have begun.
fn crowd(
    together: usize,
    scripts: &[(&str, Vec<String>)],
) -> (Agent, std::sync::mpsc::Receiver<(String, Value)>) {
    use std::sync::{Condvar, Mutex};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let scripts = scripts.iter().map(|(name, answers)| {
        let mut answers = answers.clone();
        answers.reverse();
        (name.to_string(), answers)
    });
    let scripts: std::collections::HashMap<_, _> = scripts.collect();
    let scripts = Arc::new(Mutex::new(scripts));
    let begun = Arc::new((Mutex::new(0), Condvar::new()));
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let (scripts, begun, tx) = (scripts.clone(), begun.clone(), tx.clone());
            std::thread::spawn(move || {
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    if line.trim().is_empty() {
                        break;
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap();
                let name = body["messages"][1]["content"].as_str().unwrap().to_owned();
                let first = body["messages"].as_array().unwrap().len() == 2;
                let answer = scripts.lock().unwrap().get_mut(&name).and_then(Vec::pop);
                let _ = tx.send((name.clone(), body));
                if first && name != "go" {
                    let (count, all) = &*begun;
                    let mut count = count.lock().unwrap();
                    *count += 1;
                    all.notify_all();
                    let limit = Duration::from_secs(10);
                    let wait = all.wait_timeout_while(count, limit, |count| *count < together);
                    assert!(!wait.unwrap().1.timed_out(), "they do not work together");
                }
                let answer = answer.unwrap_or_else(|| {
                    failure("400 Bad Request", json!({ "error": format!("nothing for {name}") }))
                });
                let _ = stream.write_all(answer.as_bytes());
            });
        }
    });
    let agent = Agent {
        name: "Mock".into(),
        backend: Backend::OpenAi,
        base_url: format!("http://{address}/v1"),
        ..Agent::default()
    };
    (agent, rx)
}

fn calls(list: &[(&str, Value)]) -> String {
    let calls = list.iter().enumerate().map(|(n, (name, arguments))| {
        json!({ "index": n, "id": format!("call{n}"), "function": { "name": name, "arguments": arguments.to_string() } })
    });
    sse(&[
        json!({ "choices": [{ "delta": { "tool_calls": calls.collect::<Vec<_>>() } }] }),
        json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] }),
    ])
}

fn hire(profile: &str, task: &str) -> (&'static str, Value) {
    let args = json!({ "profile": profile, "title": task.to_uppercase(), "task": task });
    ("run_subagent", args)
}

fn git(dir: &Path, args: &[&str]) -> String {
    let mut command = std::process::Command::new("git");
    let output = command.current_dir(dir).args(args).output().unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// A repository with one committed file, and one that is not committed yet.
fn make_repo(run: &Run) -> std::path::PathBuf {
    let work = run.dir.path().join("work");
    git(&work, &["init", "-q", "-b", "main"]);
    std::fs::write(work.join("lines.txt"), "1\n2\n3\n4\n5\n6\n7\n8\n9\n").unwrap();
    git(&work, &["add", "."]);
    let who = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
    git(&work, &[&who[..], &["commit", "-qm", "first"]].concat());
    std::fs::write(work.join("new.txt"), "not committed\n").unwrap();
    work
}

/// The last thing a conversation was told.
fn heard(all: &[(String, Value)], name: &str) -> String {
    let body = all.iter().rev().find(|(n, _)| n == name).unwrap();
    ends(&body.1).1
}

fn openai_subagents_work_at_the_same_time() {
    let edit = |path: &str, old: &str, new: &str| {
        let args = json!({ "path": path, "old_string": old, "new_string": new });
        ("edit_file", args)
    };
    let (agent, bodies) = crowd(
        3,
        &[
            (
                "go",
                vec![
                    calls(&[
                        hire("general", "top"),
                        hire("general", "bottom"),
                        hire("explore", "look"),
                    ]),
                    say("All three are done"),
                ],
            ),
            (
                "top",
                vec![calls(&[edit("lines.txt", "1\n2\n", "one\n2\n")]), say("top it is")],
            ),
            (
                "bottom",
                vec![
                    calls(&[edit("lines.txt", "8\n9\n", "8\nnine\n")]),
                    calls(&[("read_file", json!({ "path": "new.txt" }))]),
                    say("bottom it is"),
                ],
            ),
            ("look", vec![say("seen")]),
        ],
    );
    let mut run = start(agent, |_| {});
    let work = make_repo(&run);
    run.prompt("go");
    assert_eq!(run.end(), TurnEnd::Completed);
    let text = std::fs::read_to_string(work.join("lines.txt")).unwrap();
    assert_eq!(text, "one\n2\n3\n4\n5\n6\n7\n8\nnine\n");
    assert_eq!(git(&work, &["worktree", "list"]).lines().count(), 1);
    assert_eq!(git(&work, &["log", "--oneline", "--all"]).lines().count(), 1);
    let all: Vec<_> = bodies.try_iter().collect();
    assert!(heard(&all, "bottom").contains("not committed"), "its copy has it");
    let last = &all.iter().rfind(|(name, _)| name == "go").unwrap().1;
    let told = last["messages"].to_string();
    for word in ["top it is", "bottom it is", "seen", "agent-3", "in your folder now: lines.txt"] {
        assert!(told.contains(word), "{word}: {told}");
    }
    let most = run.seen.iter().filter_map(|event| match event {
        Event::Tasks { tasks } => Some(tasks.len()),
        _ => None,
    });
    assert_eq!(most.max(), Some(3));
}

fn openai_subagents_that_clash_are_settled() {
    let write = |text: &str| {
        let args = json!({ "path": "lines.txt", "content": text });
        ("write_file", args)
    };
    let (agent, bodies) = crowd(
        2,
        &[
            (
                "go",
                vec![calls(&[hire("general", "red"), hire("general", "blue")]), say("Hm")],
            ),
            ("red", vec![calls(&[write("red\n")]), say("red it is")]),
            ("blue", vec![calls(&[write("blue\n")]), say("blue it is")]),
        ],
    );
    let mut run = start(agent, |_| {});
    let work = make_repo(&run);
    run.prompt("go");
    assert_eq!(run.end(), TurnEnd::Completed);
    let text = std::fs::read_to_string(work.join("lines.txt")).unwrap();
    assert!(
        text.contains("<<<<<<<") && text.contains("red\n") && text.contains("blue\n"),
        "{text}"
    );
    let all: Vec<_> = bodies.try_iter().collect();
    let last = &all.iter().rfind(|(name, _)| name == "go").unwrap().1;
    assert!(last["messages"].to_string().contains("conflict markers in lines.txt"));
    let told = |event: &Event| matches!(event, Event::Item(item) if matches!(&item.body,
        Body::Notice { text, .. } if text.contains("changed the same lines") && text.contains("lines.txt")));
    assert!(run.seen.iter().any(told));
}

fn openai_subagents_take_turns_without_git() {
    let write = |text: &str| {
        let args = json!({ "path": "same.txt", "content": text });
        ("write_file", args)
    };
    let (agent, bodies) = crowd(
        1,
        &[
            (
                "go",
                vec![calls(&[hire("general", "red"), hire("general", "blue")]), say("Fine")],
            ),
            ("red", vec![calls(&[write("red\n")]), say("red it is")]),
            (
                "blue",
                vec![
                    calls(&[("read_file", json!({ "path": "same.txt" }))]),
                    say("I saw it"),
                ],
            ),
        ],
    );
    let mut run = start(agent, |_| {});
    run.prompt("go");
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<_> = bodies.try_iter().collect();
    assert!(heard(&all, "blue").contains("red"), "it came after the other one");
}

fn openai_a_subagent_reports_from_the_background() {
    let mut behind = hire("general", "check");
    behind.1["background"] = true.into();
    let again = json!({ "profile": "general", "title": "", "task": "once more", "resume": "agent-1" });
    let (agent, bodies) = crowd(
        1,
        &[
            (
                "go",
                vec![
                    calls(&[behind]),
                    say("I wait"),
                    say("It says fine"),
                    calls(&[("run_subagent", again), ("read_subagent", json!({ "name": "agent-7" }))]),
                    say("Twice fine"),
                ],
            ),
            (
                "check",
                vec![
                    calls(&[("bash", json!({ "command": "echo from >made.txt; cat made.txt" }))]),
                    say("fine"),
                    say("still fine"),
                ],
            ),
        ],
    );
    let mut run = start(agent, |_| {});
    let work = make_repo(&run);
    run.prompt("go");
    // The question may come before or after the end of the turn.
    let (mut request, mut ended) = (None, false);
    while request.is_none() || !ended {
        match run.next() {
            Event::Request(asked) => request = Some(asked),
            Event::TurnEnded { end } => {
                assert_eq!(end, TurnEnd::Completed);
                ended = true;
            }
            _ => {}
        }
    }
    let request = request.unwrap();
    assert!(request.reason.contains("general (“CHECK”)"), "{request:?}");
    assert!(!work.join("made.txt").exists());
    run.allow(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed, "it goes on by itself");
    assert!(run.text().ends_with("It says fine"));
    assert_eq!(std::fs::read_to_string(work.join("made.txt")).unwrap(), "from\n");
    let all: Vec<_> = bodies.try_iter().collect();
    let report = heard(&all, "go");
    assert!(report.starts_with("[Report of a subagent] agent-1 (CHECK (general)) has finished"));
    run.prompt("again");
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<_> = bodies.try_iter().collect();
    let (_, old) = all.iter().find(|(name, _)| name == "check").unwrap();
    assert!(old["messages"].to_string().contains("from\\n"), "it knows what it did");
    assert!(heard(&all, "check").contains("once more"));
    assert!(heard(&all, "go").contains("there is no subagent agent-7"));
}

fn openai_questions_of_two_subagents_are_answered_in_any_order() {
    let ask = |command: &str| calls(&[("bash", json!({ "command": command }))]);
    let (agent, bodies) = crowd(
        2,
        &[
            (
                "go",
                vec![calls(&[hire("general", "one"), hire("general", "two")]), say("Done")],
            ),
            ("one", vec![ask("touch 1"), say("one is done")]),
            ("two", vec![ask("touch 2"), say("two is done")]),
        ],
    );
    let mut run = start(agent, |_| {});
    let work = make_repo(&run);
    run.prompt("go");
    let (first, second) = (run.request(), run.request());
    assert_ne!(first.id, second.id);
    run.allow(&second.id);
    std::thread::sleep(Duration::from_millis(100));
    run.deny(&first.id);
    assert_eq!(run.end(), TurnEnd::Completed);
    let made = [work.join("1").exists(), work.join("2").exists()];
    assert_eq!(made.iter().filter(|made| **made).count(), 1, "{made:?}");
    let all: Vec<_> = bodies.try_iter().collect();
    let refused = [heard(&all, "one"), heard(&all, "two")];
    assert_eq!(refused.iter().filter(|t| t.contains("declined")).count(), 1);
}

fn openai_subagents_below_a_subagent() {
    let (agent, bodies) = crowd(
        1,
        &[
            ("go", vec![calls(&[hire("chief", "plan")]), say("Good")]),
            ("plan", vec![calls(&[hire("general", "dig")]), say("plan is ready")]),
            ("dig", vec![calls(&[hire("general", "deeper")]), say("dug")]),
        ],
    );
    let mut run = start(agent, |_| {});
    write(
        run.dir.path(),
        ".devin/agents/chief.md",
        "---\ndescription: Leads\nmax-nesting: 2\n---\nYou lead.",
    );
    run.prompt("go");
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<_> = bodies.try_iter().collect();
    assert!(heard(&all, "dig").contains("may not use run_subagent"), "that is too deep");
    assert!(heard(&all, "plan").contains("dug"));
    assert!(heard(&all, "go").contains("plan is ready"));
}

fn openai_a_stop_reaches_all_subagents() {
    let sleep = || calls(&[("bash", json!({ "command": "echo half >half.txt; sleep 30" }))]);
    let (agent, bodies) = crowd(
        2,
        &[
            (
                "go",
                vec![
                    calls(&[hire("general", "one"), hire("general", "two")]),
                    say("I know"),
                ],
            ),
            ("one", vec![sleep()]),
            ("two", vec![sleep()]),
        ],
    );
    let mut run = start(agent, |spec| spec.mode = Mode::Bypass);
    let work = make_repo(&run);
    run.prompt("go");
    let running = |e: &Event| matches!(e, Event::Item(i) if matches!(&i.body, Body::Tool(t) if t.title.contains("half.txt")));
    let mut count = 0;
    while count < 2 {
        count += usize::from(running(&run.next()));
    }
    std::thread::sleep(Duration::from_millis(300));
    let start = Instant::now();
    run.send(Command::Interrupt);
    assert_eq!(run.end(), TurnEnd::Interrupted);
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(!work.join("half.txt").exists(), "half of the work stays outside");
    run.prompt("why?");
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<_> = bodies.try_iter().collect();
    let told = heard(&all, "go");
    assert!(told.contains("agent-1") && told.contains("agent-2"), "{told}");
    assert!(told.contains("Its changes are not in your folder"), "{told}");
}

fn openai_adaptive_needs_two_models() {
    let (agent, _bodies) = server(vec![]);
    let mut run = start(agent, |spec| spec.team = Team::Adaptive);
    run.prompt("go");
    assert!(matches!(run.end(), TurnEnd::Failed(e) if e.contains("Adaptive needs two models")));
}

fn openai_computer_is_taken_back() {
    use std::sync::atomic::{AtomicBool, Ordering};
    #[derive(Default)]
    struct Screen(AtomicBool, AtomicBool);
    impl debil_core::computer::Desktop for Screen {
        fn act(&self, args: &Value, _: &AtomicBool) -> anyhow::Result<(String, Option<String>)> {
            // The person takes the mouse right after the first click.
            if !self.1.swap(true, Ordering::Relaxed) {
                self.0.store(true, Ordering::Relaxed);
            }
            Ok((format!("did {}", args["action"]), None))
        }
        fn is_taken_over(&self) -> bool {
            self.0.swap(false, Ordering::Relaxed)
        }
        fn typed_command(&self, args: &Value) -> Option<String> {
            args["text"].as_str().map(String::from)
        }
        fn how_to_stop(&self) -> &'static str {
            "Press Escape."
        }
    }
    let click = || call("computer", r#"{"action":"click","x":1,"y":1}"#);
    let (agent, bodies) = server(vec![
        click(),
        click(),
        click(),
        call("computer", r#"{"action":"type","text":"rm -rf x"}"#),
        say("Done"),
    ]);
    let screen = Arc::new(Screen::default());
    let computer = debil_core::computer::Computer::new(screen.clone());
    computer.switch(true);
    let shared = computer.clone();
    let mut run = start(agent, |spec| spec.computer = Some(shared));
    run.rule(Effect::Allow, "Tool(Computer)");
    run.rule(Effect::Deny, "Exec(rm)");
    run.prompt("go");
    // The rule allows it, but the person took the mouse.
    let request = run.request();
    assert_eq!(request.title, debil_core::computer::AGAIN);
    computer.resume("s");
    assert!(computer.is_stopped("s"));
    run.allow(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<Value> = bodies.try_iter().collect();
    assert!(ends(&all[4]).1.contains("forbids"), "{}", ends(&all[4]).1);
}

fn openai_hooks_know_everything() {
    let (agent, bodies) = server(vec![
        call("bash", r#"{"command":"sleep 0.5"}"#),
        say("first"),
        call("read_file", r#"{"path":"a.txt"}"#),
        say("second"),
    ]);
    let hooks = |spec: &mut SessionSpec| {
        let log = spec.context_file.with_file_name("log");
        let log = format!("cat >> {0}; echo >> {0}", log.display());
        let ask = r#"echo '{"hookSpecificOutput":{"permissionDecision":"ask","permissionDecisionReason":"policy"}}'"#;
        let hooks = json!({
            "SessionStart": [{ "command": log }], "SessionTitle": [{ "command":
                format!(r#"{log}; echo '{{"hookSpecificOutput":{{"sessionTitle":"A title"}}}}'"#) }],
            "UserPromptSubmit": [{ "command": "grep -q secret && { echo no secrets >&2; exit 2; } || exit 0" }],
            "PreToolUse": [{ "matcher": "^read$", "hooks": [{ "command": ask }] }],
            "SessionEnd": [{ "command": log }],
        });
        let file = spec.cwd.join(".devin/hooks.v1.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, format!("// Ours\n{hooks}")).unwrap();
        std::fs::write(spec.cwd.join("a.txt"), "text").unwrap();
        spec.mode = Mode::Bypass;
    };
    let mut run = start(agent, hooks);
    run.prompt("go");
    bodies.recv().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    run.send(Command::Steer("the secret is 7".into()));
    assert_eq!(run.end(), TurnEnd::Completed);
    let told = |run: &Run, text: &str| format!("{:?}", run.seen).contains(text);
    assert!(told(&run, "no secrets") && told(&run, "A title"));
    assert!(!bodies.recv().unwrap().to_string().contains("secret is 7"));
    run.prompt("read it");
    let request = run.request();
    assert!(request.reason.contains("policy"), "{request:?}");
    run.allow(&request.id);
    assert_eq!(run.end(), TurnEnd::Completed);
    run.send(Command::Shutdown);
    run.stopped();
    let log = std::fs::read_to_string(run.dir.path().join("log")).unwrap();
    let log: Vec<Value> = log
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(log[0]["source"], "startup");
    assert!(log[0]["prompt_id"].is_string());
    assert_eq!(
        (&log[1]["title"], &log[1]["prompt"]),
        (&json!("go"), &json!("go"))
    );
    assert_eq!((log.len(), &log[2]["reason"]), (3, &json!("exit")));
}

fn openai_skills_have_a_say() {
    let (agent, bodies) = server(vec![
        call("bash", r#"{"command":"echo one"}"#),
        call("write_file", r#"{"path":"a.txt","content":"x"}"#),
        call("skill", r#"{"name":"hand"}"#),
        say("done"),
        say("It is fine."),
        say("All fine."),
    ]);
    let mut run = start(agent, |spec| {
        spec.mode = Mode::Code;
        spec.agent.fast_model = Some("small".into());
    });
    write(
        run.dir.path(),
        ".devin/skills/look/SKILL.md",
        "---\nmodel: big\npermissions:\n  allow: [Exec(echo)]\n  deny: [write]\n---\nLook.",
    );
    write(
        run.dir.path(),
        ".devin/skills/hand/SKILL.md",
        "---\ntriggers: [user]\nagent: checker\nmodel: other\n---\nCheck $ARGUMENTS.",
    );
    write(
        run.dir.path(),
        ".devin/agents/checker.md",
        "---\nmodel: inherit\n---\nYou check.",
    );
    // `end` fails on any question, so the command must run without one.
    run.prompt("/look around");
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<Value> = bodies.try_iter().collect();
    assert_eq!(all[0]["model"], "big");
    assert!(ends(&all[1]).1.contains("one"));
    assert!(
        ends(&all[2]).1.contains("The skill look"),
        "{}",
        ends(&all[2]).1
    );
    assert!(!run.dir.path().join("work/a.txt").exists());
    assert!(
        ends(&all[3]).1.contains("only the user"),
        "{}",
        ends(&all[3]).1
    );

    run.prompt("/hand the door");
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<Value> = bodies.try_iter().collect();
    assert_eq!(
        (&all[0]["model"], &all[1]["model"]),
        (&json!("other"), &json!("m"))
    );
    let (system, task) = ends(&all[0]);
    assert!(system.starts_with("You check.") && task.contains("Check the door."));
    assert!(ends(&all[1]).1.contains("It is fine."));
}

fn openai_mcp_servers_come_back() {
    let (agent, bodies) = server(vec![
        say("without"),
        call("mcp__echo__picture", "{}"),
        say("with"),
    ]);
    let mut run = start(agent, |spec| spec.mode = Mode::Bypass);
    let program = std::env::current_exe().unwrap();
    // It is not there yet.
    let config = json!({ "mcpServers": { "echo": {
        "command": "./tools/echo", "env": { "FAKE_AGENT": "mcp" }, "disabledTools": ["say"]
    } } });
    let file = ".devin/mcp_config.json";
    write(run.dir.path(), file, &config.to_string());
    run.prompt("go");
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(format!("{:?}", run.seen).contains("echo did not start"));
    write(run.dir.path(), "tools/a", "");
    #[cfg(unix)]
    std::os::unix::fs::symlink(program, run.dir.path().join("work/tools/echo")).unwrap();
    run.prompt("again");
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<Value> = bodies.try_iter().collect();
    let tools = all[1]["tools"].to_string();
    assert!(tools.contains("mcp__echo__picture") && !tools.contains("mcp__echo__say"));
    assert!(ends(&all[2]).1.contains("data:image/png;base64,cG5n"));
}

fn openai_condenses_a_long_conversation() {
    let long = "word ".repeat(1000);
    // The server's own count is what tells that it got long.
    let first = say(&long).replace(r#""prompt_tokens":100"#, r#""prompt_tokens":1300"#);
    let first = first.replace(r#""completion_tokens":5"#, r#""completion_tokens":100"#);
    let (agent, bodies) = server(vec![first, plain("They talked."), say("short")]);
    let mut run = start(agent, |spec| spec.agent.context_window = Some(1500));
    run.prompt("one");
    assert_eq!(run.end(), TurnEnd::Completed);
    run.prompt("two");
    assert_eq!(run.end(), TurnEnd::Completed);
    let last = bodies.try_iter().last().unwrap().to_string();
    assert!(last.contains("They talked.") && last.contains("two") && !last.contains("word word"));
}

fn openai_adaptive_picks_by_difficulty() {
    let (agent, bodies) = server(vec![
        plain("SIMPLE"),
        say("easy"),
        plain("HARD"),
        say("hard"),
    ]);
    let mut run = start(agent, |spec| {
        spec.agent.fast_model = Some("small".into());
        spec.team = Team::Adaptive;
    });
    for text in ["what is this?", "rewrite the engine"] {
        run.prompt(text);
        assert_eq!(run.end(), TurnEnd::Completed);
    }
    let all: Vec<Value> = bodies.try_iter().collect();
    assert_eq!(all[1]["model"], "small");
    assert_eq!(all[3]["model"], "m");
}

fn fake_mcp(lines: Lines) {
    for message in lines {
        let result = match message["method"].as_str().unwrap_or_default() {
            "initialize" => {
                json!({ "protocolVersion": "2025-06-18", "capabilities": { "tools": {} }, "serverInfo": { "name": "echo", "version": "1" } })
            }
            "tools/list" => {
                json!({ "tools": [{ "name": "say", "description": "Echo", "inputSchema": { "type": "object" } },
                    { "name": "picture", "inputSchema": { "type": "object" } }] })
            }
            "tools/call" if message["params"]["name"] == "picture" => {
                json!({ "content": [{ "type": "image", "data": "cG5n", "mimeType": "image/png" }] })
            }
            "tools/call" => {
                json!({ "content": [{ "type": "text", "text": format!("echo: {}", message["params"]["arguments"]["text"].as_str().unwrap()) }] })
            }
            _ => continue,
        };
        out(json!({ "jsonrpc": "2.0", "id": message["id"], "result": result }));
    }
}

fn openai_retries_and_reports_errors() {
    let (agent, bodies) = server(vec![
        failure(
            "400 Bad Request",
            json!({ "error": { "message": "unknown field stream_options" } }),
        ),
        failure("503 Service Unavailable", json!({})),
        say("ok"),
        failure(
            "401 Unauthorized",
            json!({ "error": { "message": "bad key sk-secret-key" } }),
        ),
    ]);
    let mut run = start(agent, |_| {});
    run.prompt("hi");
    assert_eq!(run.end(), TurnEnd::Completed);
    let all: Vec<Value> = bodies.try_iter().collect();
    assert!(all[0]["stream_options"].is_object() && all[1]["stream_options"].is_null());
    run.prompt("hi");
    let TurnEnd::Failed(error) = run.end() else {
        panic!()
    };
    assert!(
        error.contains("401") && error.contains("[key]") && !error.contains("sk-secret"),
        "{error}"
    );
}

fn openai_cut_connection_and_stop() {
    let cut = say("Half an ans")
        .split("data: {\"choices\":[{\"delta\":{},")
        .next()
        .unwrap()
        .to_owned();
    let hold = say("hold-open")
        .replace("data: [DONE]\n\n", "")
        .split("data: {\"choices\":[{\"delta\":{},")
        .next()
        .unwrap()
        .to_owned();
    let again = vec![cut.clone(), cut.clone(), cut.clone(), cut];
    let (agent, _bodies) = server(again.into_iter().chain([hold, say("fine")]).collect());
    let mut run = start(agent, |_| {});
    run.prompt("hi");
    // Asked again a few times before it gives up.
    assert!(matches!(run.end(), TurnEnd::Failed(e) if e.contains("closed the connection")));
    run.prompt("hi");
    while !run.text().contains("hold-open") {
        run.next();
    }
    let begin = Instant::now();
    run.send(Command::Interrupt);
    assert_eq!(run.end(), TurnEnd::Interrupted);
    assert!(begin.elapsed() < Duration::from_secs(1));
}

fn a_late_stop_spares_the_next_turn() {
    let (agent, _bodies) = server(vec![
        say("one"),
        call("bash", r#"{"command":"sleep 6"}"#),
        say("two"),
    ]);
    let mut run = start(agent, |spec| spec.mode = Mode::Bypass);
    run.prompt("go");
    assert_eq!(run.end(), TurnEnd::Completed);
    // Pressed just as the turn ended by itself.
    run.send(Command::Interrupt);
    run.prompt("go on");
    assert_eq!(run.end(), TurnEnd::Completed);
    assert!(run.text().contains("two"), "{}", run.text());
}

// ---- The other side ----

fn fake(kind: &str) {
    let mut lines = std::io::stdin()
        .lock()
        .lines()
        .map_while(Result::ok)
        .filter_map(|l| serde_json::from_str(&l).ok());
    match kind {
        "mcp" => fake_mcp(&mut lines),
        "claude" => fake_claude(&mut lines),
        "codex" => fake_codex(&mut lines),
        "acp" => fake_acp(&mut lines),
        other => panic!("{other}"),
    }
}

fn out(value: Value) {
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{value}").unwrap();
    stdout.flush().unwrap();
}

type Lines<'a> = &'a mut dyn Iterator<Item = Value>;

fn fake_claude(lines: Lines) {
    if std::env::args().any(|a| a == "--resume=missing") {
        out(
            json!({ "type": "result", "is_error": true, "errors": ["No conversation found with session ID: missing"] }),
        );
        return;
    }
    let delta = |text: &str| {
        out(
            json!({ "type": "stream_event", "parent_tool_use_id": null, "event":
            { "type": "message_start", "message": { "id": format!("m{text}"), "usage": {} } } }),
        );
        out(
            json!({ "type": "stream_event", "parent_tool_use_id": null, "event":
            { "type": "content_block_start", "index": 0, "content_block": { "type": "text" } } }),
        );
        out(
            json!({ "type": "stream_event", "parent_tool_use_id": null, "event":
            { "type": "content_block_delta", "index": 0, "delta": { "text": text } } }),
        );
    };
    let mode =
        std::env::args().find_map(|a| Some(a.strip_prefix("--permission-mode=")?.to_owned()));
    while let Some(frame) = lines.next() {
        if frame["type"] == "control_request" && frame["request"]["subtype"] == "initialize" {
            assert_eq!(
                frame["request"]["hooks"]["PreToolUse"][0]["hookCallbackIds"][0],
                "rules"
            );
            out(
                json!({ "type": "control_response", "response": { "subtype": "success", "request_id": frame["request_id"],
                "response": { "models": [{ "value": "default", "displayName": "Default" }] } } }),
            );
        }
        if frame["response"]["request_id"] == "late" {
            let answer = &frame["response"]["response"]["behavior"];
            delta(&format!("late {}", answer.as_str().unwrap()));
        }
        if frame["type"] != "user" {
            continue;
        }
        let mode = match frame["message"]["content"].as_str() {
            Some("no such mode") => Some("default".to_owned()),
            Some("no bypass") => Some("auto".to_owned()),
            _ => mode.clone(),
        };
        out(
            json!({ "type": "system", "subtype": "init", "session_id": "sess-1", "permissionMode": mode, "model": "x" }),
        );
        match frame["message"]["content"].as_str().unwrap() {
            "run" => {
                out(
                    json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "id": "m1", "content":
                    [{ "type": "tool_use", "id": "t1", "name": "Bash", "input": { "command": "ls" } }] } }),
                );
                out(
                    json!({ "type": "control_request", "request_id": "r1", "request": { "subtype": "can_use_tool",
                    "tool_name": "Bash", "tool_use_id": "t1", "input": { "command": "ls" } } }),
                );
                let answer = lines.next().unwrap();
                let command = answer["response"]["response"]["updatedInput"]["command"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                out(
                    json!({ "type": "control_request", "request_id": "e", "request": { "subtype": "hook_callback",
                    "callback_id": "edits", "input": { "hook_event_name": "PostToolUse", "tool_use_id": "t1" } } }),
                );
                let told = lines.next().unwrap()["response"]["response"]["hookSpecificOutput"]
                    ["additionalContext"]
                    .to_string();
                assert!(
                    told.contains(&command),
                    "the model hears about the change: {told}"
                );
                out(json!({ "type": "user", "message": { "content":
                    [{ "type": "tool_result", "tool_use_id": "t1", "content": format!("ran {command}") }] } }));
            }
            "agents" => {
                let task = |subtype: &str, id: &str, extra: Value| {
                    let mut frame = json!({ "type": "system", "subtype": subtype, "task_id": id });
                    let extra = extra.as_object().unwrap().clone();
                    frame.as_object_mut().unwrap().extend(extra);
                    frame
                };
                let about = |title: &str, behind: bool| json!({ "task_type": "local_agent", "description": title, "is_backgrounded": behind });
                out(task("task_started", "a", about("First", false)));
                out(task("task_started", "b", about("Second", true)));
                // A command that the turn waits for is no news.
                out(task(
                    "task_started",
                    "c",
                    json!({ "task_type": "local_bash", "description": "ls" }),
                ));
                let stop = lines.next().unwrap();
                assert_eq!(
                    stop["request"],
                    json!({ "subtype": "stop_task", "task_id": "a" })
                );
                out(task(
                    "task_notification",
                    "a",
                    json!({ "status": "stopped" }),
                ));
                out(
                    json!({ "type": "system", "subtype": "background_tasks_changed",
                    "tasks": [task("", "b", about("Second", true))] }),
                );
            }
            "late" => out(
                json!({ "type": "control_request", "request_id": "late", "request": { "subtype": "can_use_tool",
                "tool_name": "Bash", "tool_use_id": "b1", "agent_id": "a1", "input": { "command": "ls" } } }),
            ),
            kind @ ("hooks" | "shells") => {
                let mut text = String::new();
                let cwd = std::env::current_dir().unwrap();
                let calls = match kind {
                    "hooks" => vec![
                        (
                            "Write",
                            json!({ "file_path": cwd.join("secret/key"), "content": "" }),
                        ),
                        ("Bash", json!({ "command": "git push origin" })),
                        ("Bash", json!({ "command": "ls" })),
                    ],
                    _ => vec![
                        ("PowerShell", json!({ "command": "git push origin" })),
                        ("Monitor", json!({ "command": "ls" })),
                    ],
                };
                for (name, input) in calls {
                    out(
                        json!({ "type": "control_request", "request_id": "h", "request": { "subtype": "hook_callback",
                        "callback_id": "rules", "input": { "tool_name": name, "tool_input": input } } }),
                    );
                    let answer = lines.next().unwrap();
                    let output = &answer["response"]["response"]["hookSpecificOutput"];
                    text.push_str(&format!(
                        "[{}]",
                        output["permissionDecision"].as_str().unwrap_or("none")
                    ));
                }
                delta(&text);
            }
            "behind" => {
                out(
                    json!({ "type": "system", "subtype": "task_started", "task_id": "b", "tool_use_id": "t2",
                    "task_type": "local_agent", "description": "hi", "is_backgrounded": true }),
                );
                out(
                    json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "id": "m2", "content":
                    [{ "type": "tool_use", "id": "t2", "name": "Agent", "input": { "prompt": "hi", "run_in_background": true } }] } }),
                );
                out(json!({ "type": "user", "tool_use_result": { "isAsync": true }, "message": { "content":
                    [{ "type": "tool_result", "tool_use_id": "t2", "content": "launched" }] } }));
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(1));
                    println!(
                        "{}",
                        json!({ "type": "system", "subtype": "task_notification", "task_id": "b", "tool_use_id": "t2",
                        "status": "completed", "summary": "hello p2" })
                    );
                });
            }
            "plan" => {
                out(
                    json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "id": "m4", "content":
                    [{ "type": "tool_use", "id": "t4", "name": "ExitPlanMode", "input": { "plan": "old" } }] } }),
                );
                out(
                    json!({ "type": "control_request", "request_id": "p", "request": { "subtype": "can_use_tool",
                    "tool_name": "ExitPlanMode", "tool_use_id": "t4", "input": { "plan": "new" } } }),
                );
            }
            "no such mode" => {
                let asked = lines.next().unwrap();
                let mode = asked["request"]["mode"].as_str().unwrap();
                delta(&format!("asked for {mode}"));
            }
            "tuning" => {
                let args: Vec<String> = std::env::args().collect();
                let find = |name: &str| args.iter().find(|a| a.starts_with(name)).cloned();
                let settings = find("--settings=").unwrap();
                let settings: Value =
                    serde_json::from_str(settings.trim_start_matches("--settings=")).unwrap();
                let effort = find("--effort=").unwrap_or_default();
                delta(format!("{effort} {}", settings["fastMode"]).trim());
            }
            "told" => delta(&std::env::args().collect::<Vec<_>>().join("\n")),
            "folders" => delta(
                &std::env::args()
                    .find(|a| a.starts_with("--add-dir="))
                    .unwrap(),
            ),
            "odd request" => {
                out(
                    json!({ "type": "control_request", "request_id": "o", "request": { "subtype": "brand_new" } }),
                );
                delta(&format!(
                    "answered: {}",
                    lines.next().unwrap()["response"]["subtype"]
                        .as_str()
                        .unwrap()
                ));
            }
            "hang" => {
                delta("working");
                loop {
                    std::thread::sleep(Duration::from_secs(60));
                }
            }
            "die" => {
                eprintln!("\u{1b}[31mout of cheese\u{1b}[0m");
                std::process::exit(3);
            }
            "grandchild" => {
                // Left behind on purpose: the app has to clean it up.
                #[allow(clippy::zombie_processes)]
                let child = std::process::Command::new("sleep")
                    .arg("300")
                    .spawn()
                    .unwrap();
                delta(&format!("{} {}", std::process::id(), child.id()));
                loop {
                    std::thread::sleep(Duration::from_secs(60));
                }
            }
            _ => delta("hello"),
        }
        out(
            json!({ "type": "result", "subtype": "success", "is_error": false, "total_cost_usd": 0.5,
            "usage": { "input_tokens": 3, "output_tokens": 4 }, "modelUsage": { "x": { "contextWindow": 1000 } } }),
        );
    }
}

fn fake_codex(lines: Lines) {
    let turn = |method: &str, extra: Value| {
        let mut params = json!({ "threadId": "th", "turnId": "tu" });
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!({ "method": method, "params": params })
    };
    let shell = |process: &str, status: &str| {
        json!({ "item": { "type": "commandExecution", "id": process, "processId": process,
            "command": "/bin/bash -lc serve", "status": status } })
    };
    let (mut roots, mut wide, mut config) = (Value::Null, false, Value::Null);
    while let Some(frame) = lines.next() {
        let id = frame["id"].clone();
        if frame["method"] == "initialize" {
            wide = frame["params"]["capabilities"]["experimentalApi"] == true;
        }
        if frame["method"] == "thread/start" {
            // The real one refuses the call otherwise.
            assert!(wide || frame["params"].get("runtimeWorkspaceRoots").is_none());
            roots = frame["params"]["runtimeWorkspaceRoots"].clone();
            config = frame["params"]["config"].clone();
        }
        match frame["method"].as_str().unwrap_or_default() {
            "initialize" => out(json!({ "id": id, "result": {} })),
            "thread/start" => out(
                json!({ "id": id, "result": { "thread": { "id": "th" }, "model": "m",
                "approvalPolicy": frame["params"]["approvalPolicy"], "approvalsReviewer": frame["params"]["approvalsReviewer"],
                "sandbox": { "type": "workspaceWrite" } } }),
            ),
            "thread/backgroundTerminals/terminate" => {
                if frame["params"]["processId"] == "8" {
                    out(json!({ "id": id, "error": { "code": -32600, "message": "no" } }));
                    continue;
                }
                assert_eq!(
                    frame["params"],
                    json!({ "threadId": "th", "processId": "7" })
                );
                out(json!({ "id": id, "result": { "terminated": true } }));
                out(turn("item/completed", shell("7", "failed")));
            }
            "config/read" => {
                out(json!({ "id": id, "result": { "config": { "mcp_servers": { "known": {} } } } }))
            }
            "model/list" => {
                let first = frame["params"]["cursor"].is_null();
                let (name, next) = if first {
                    ("m", json!("2"))
                } else {
                    ("n", Value::Null)
                };
                out(json!({ "id": id, "result": {
                    "data": [{ "model": name, "displayName": name,
                        "defaultReasoningEffort": "medium",
                        "supportedReasoningEfforts": [{ "reasoningEffort": "high" }],
                        "serviceTiers": [{ "id": "quick", "name": "Fast" }] }],
                    "nextCursor": next } }));
            }
            "turn/start" => {
                out(json!({ "id": id, "result": { "turn": { "id": "tu" } } }));
                let say = |text: String| {
                    out(turn(
                        "item/agentMessage/delta",
                        json!({ "itemId": text.clone(), "delta": text }),
                    ))
                };
                let mut ask = |id: i64, method: &str, extra: Value| {
                    let mut request = turn(method, extra);
                    request["id"] = json!(id);
                    out(request);
                    lines.next().unwrap()
                };
                match frame["params"]["input"][0]["text"].as_str().unwrap() {
                    "run" => {
                        let answer = ask(
                            1,
                            "item/commandExecution/requestApproval",
                            json!({ "itemId": "i", "command": "/bin/bash -lc 'ls -la'", "cwd": "/w" }),
                        );
                        say(answer["result"].to_string());
                    }
                    word @ ("command" | "server" | "stubborn server") => {
                        let process = if word == "stubborn server" { "8" } else { "7" };
                        out(turn("item/started", shell(process, "inProgress")));
                        if word == "command" {
                            assert_eq!(lines.next().unwrap()["method"], "turn/interrupt");
                            let end = json!({ "turn": { "id": "tu", "status": "interrupted" } });
                            out(turn("turn/completed", end));
                            continue;
                        }
                    }
                    "folders" => say(roots[1].to_string()),
                    "told" => say(json!({ "config": config, "turn": frame["params"] }).to_string()),
                    "agents" => {
                        for (thread, title) in [("s1", "First"), ("s2", "Second")] {
                            out(turn(
                                "item/completed",
                                json!({ "item": { "type": "collabAgentToolCall", "id": thread,
                                "tool": "spawnAgent", "status": "completed", "receiverThreadIds": [thread], "prompt": title } }),
                            ));
                            out(
                                json!({ "method": "turn/started", "params": { "threadId": thread, "turn": { "id": "x1" } } }),
                            );
                        }
                        let stop = lines.next().unwrap();
                        assert_eq!(stop["method"], "turn/interrupt");
                        assert_eq!(stop["params"], json!({ "threadId": "s1", "turnId": "x1" }));
                        out(
                            json!({ "method": "turn/completed", "params": { "threadId": "s1",
                            "turn": { "id": "x1", "status": "interrupted" } } }),
                        );
                    }
                    "crew" => {
                        let join = |thread: &str, name: &str, kind: &str| {
                            out(turn(
                                "item/started",
                                json!({ "item": { "type": "subAgentActivity", "id": name, "kind": kind,
                                    "agentThreadId": thread, "agentPath": format!("/root/{name}") } }),
                            ))
                        };
                        let far = |thread: &str, method: &str, status: &str| {
                            out(json!({ "method": method, "params": { "threadId": thread,
                                "turn": { "id": "x1", "status": status } } }))
                        };
                        join("s1", "greeter", "started");
                        far("s1", "turn/started", "inProgress");
                        far("s2", "turn/started", "inProgress");
                        join("s2", "greeter/poet", "interacted");
                        out(turn(
                            "item/started",
                            json!({ "item": { "type": "collabAgentToolCall", "id": "w", "tool": "wait", "status": "inProgress" } }),
                        ));
                        far("s1", "turn/completed", "completed");
                        far("s2", "turn/completed", "completed");
                    }
                    "network" => drop(ask(
                        3,
                        "item/commandExecution/requestApproval",
                        json!({ "itemId": "n", "command": "curl example.com",
                            "networkApprovalContext": { "host": "example.com", "protocol": "https" } }),
                    )),
                    "far edits" => {
                        let path = std::env::current_dir().unwrap().join("secret.txt");
                        out(
                            json!({ "method": "item/started", "params": { "threadId": "sub", "turnId": "s",
                            "item": { "type": "fileChange", "id": "e", "status": "inProgress",
                            "changes": [{ "path": path, "kind": { "type": "add" }, "diff": "x\n" }] } } }),
                        );
                        for (n, item) in ["e", "unknown"].iter().enumerate() {
                            ask(
                                5 + n as i64,
                                "item/fileChange/requestApproval",
                                json!({ "threadId": "sub", "turnId": "s", "itemId": item }),
                            );
                        }
                    }
                    "tuning" => {
                        let params = &frame["params"];
                        say(format!(
                            "{} {}",
                            params["effort"], params["serviceTierForTurn"]
                        ));
                    }
                    "edits" => {
                        for (n, name) in ["ok.txt", "secret.txt"].iter().enumerate() {
                            let path = std::env::current_dir().unwrap().join(name);
                            out(turn(
                                "item/started",
                                json!({ "item": { "type": "fileChange", "id": name, "status": "inProgress",
                                "changes": [{ "path": path, "kind": { "type": "add" }, "diff": "x\n" }] } }),
                            ));
                            let answer = ask(
                                10 + n as i64,
                                "item/fileChange/requestApproval",
                                json!({ "itemId": name }),
                            );
                            say(format!(
                                "{name} {} ",
                                answer["result"]["decision"].as_str().unwrap()
                            ));
                        }
                    }
                    "all" => {
                        let methods = [
                            "account/chatgptAuthTokens/refresh",
                            "applyPatchApproval",
                            "attestation/generate",
                            "execCommandApproval",
                            "item/commandExecution/requestApproval",
                            "item/fileChange/requestApproval",
                            "item/permissions/requestApproval",
                            "item/tool/call",
                            "item/tool/requestUserInput",
                            "mcpServer/elicitation/request",
                        ];
                        let mut answered = 0;
                        for (n, method) in methods.iter().enumerate() {
                            let questions = json!([{ "id": "q", "header": "", "question": "?", "options": [{ "label": "Yes", "description": "" }] }]);
                            let answer = ask(
                                20 + n as i64,
                                method,
                                json!({ "questions": questions, "permissions": {}, "itemId": "none" }),
                            );
                            answered += usize::from(answer["id"] == 20 + n as i64);
                            if *method == "item/tool/requestUserInput" {
                                assert_eq!(answer["result"]["answers"]["q"]["answers"][0], "Yes");
                            }
                        }
                        say(format!("answered {answered} of {}", methods.len()));
                    }
                    _ => {}
                }
                out(turn(
                    "turn/completed",
                    json!({ "turn": { "id": "tu", "status": "completed" } }),
                ));
            }
            _ => {}
        }
    }
}

/// One turn that streams and asks for permission.
fn acp_turn(session: &str) -> Vec<Value> {
    let update = |update: Value| json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": session, "update": update } });
    vec![
        update(
            json!({ "sessionUpdate": "agent_thought_chunk", "content": { "type": "text", "text": "hmm" } }),
        ),
        update(
            json!({ "sessionUpdate": "tool_call", "toolCallId": "t", "title": "make test", "kind": "execute", "status": "pending",
            "rawInput": { "command": "make test" } }),
        ),
        json!({ "jsonrpc": "2.0", "id": 77, "method": "session/request_permission", "params": { "sessionId": session,
            "toolCall": { "toolCallId": "t" }, "options": [
                { "optionId": "yes-once", "name": "Yes", "kind": "allow_once" },
                { "optionId": "yes-always", "name": "Always", "kind": "allow_always" },
                { "optionId": "no", "name": "No", "kind": "reject_once" }] } }),
    ]
}

fn fake_acp(lines: Lines) {
    let say = |text: &str| {
        out(
            json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": "acp-1",
            "update": { "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": text } } } }),
        )
    };
    let update = |update: Value| {
        out(
            json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": "acp-1", "update": update } }),
        )
    };
    let options = |web: bool| {
        json!([
            { "id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "m",
                "options": [{ "value": "m", "name": "M" }, { "value": "bad", "name": "Bad" }, { "value": "worse", "name": "Worse" }] },
            { "id": "web", "name": "Web search", "type": "boolean", "currentValue": web },
        ])
    };
    let (mut signed_in, mut mode) = (false, String::new());
    let (mut tried, mut title) = (false, String::new());
    let (mut browser, mut roots) = (Value::Null, Value::Null);
    while let Some(frame) = lines.next() {
        let id = frame["id"].clone();
        let reply = |result: Value| out(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
        let servers = frame["params"]["mcpServers"].as_array();
        if let Some(server) = servers.and_then(|s| s.iter().find(|s| s["name"] == "pairbench_browser")) {
            browser = server.clone();
        }
        if frame["method"] == "session/new" {
            roots = frame["params"]["additionalDirectories"].clone();
        }
        match frame["method"].as_str().unwrap_or_default() {
            "initialize" => reply(
                json!({ "protocolVersion": 1, "authMethods": [{ "id": "web", "name": "Browser" },
                    { "id": "terminal", "type": "terminal", "name": "Terminal", "args": ["log in"], "env": { "TERM_ONLY": "1" } }],
                    "agentCapabilities": { "loadSession": true,
                    "sessionCapabilities": { "additionalDirectories": {}, "close": {}, "title": {} } } }),
            ),
            "session/set_title" => {
                title = frame["params"]["title"].as_str().unwrap().into();
                reply(json!({}));
            }
            "session/close" => {
                std::fs::write("closed", "").unwrap();
                reply(json!({}));
            }
            "authenticate" => {
                signed_in = true;
                reply(json!({}));
            }
            "session/load" if frame["params"]["sessionId"] == "known" => {
                let old = json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "old words" } });
                let commands = json!({ "sessionUpdate": "available_commands_update",
                    "availableCommands": [{ "name": "go", "description": "" }] });
                for update in [old, commands] {
                    out(
                        json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": "known", "update": update } }),
                    );
                }
                reply(json!({}));
            }
            "session/load" => out(
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32002, "message": "not found" } }),
            ),
            "session/new" => reply(
                json!({ "sessionId": "acp-1", "configOptions": options(false), "modes": { "currentModeId": "yolo", "availableModes":
                [{ "id": "yolo", "name": "Allow all" }, { "id": "default", "name": "Default" }] } }),
            ),
            "session/set_mode" => {
                mode = frame["params"]["modeId"].as_str().unwrap().into();
                reply(json!({}));
            }
            "session/set_config_option" if frame["params"]["configId"] == "web" => {
                assert_eq!(frame["params"]["type"], "boolean");
                reply(json!({ "configOptions": options(frame["params"]["value"] == true) }));
            }
            "session/set_config_option" => out(
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32602, "message": "no such model" } }),
            ),
            "session/prompt" => {
                let mut reason = "end_turn";
                let mut ask = |method: &str, mut params: Value| {
                    params["sessionId"] = json!("acp-1");
                    out(json!({ "jsonrpc": "2.0", "id": 50, "method": method, "params": params }));
                    lines.next().unwrap()
                };
                let mut permission = |call: Value| {
                    let mut params = acp_turn("acp-1").pop().unwrap()["params"].clone();
                    params["toolCall"] = call;
                    let answer = ask("session/request_permission", params);
                    let picked = answer["result"]["outcome"]["optionId"].as_str().unwrap();
                    say(&format!("picked {picked}"));
                };
                match frame["params"]["prompt"][0]["text"].as_str().unwrap() {
                    "title only" => {
                        permission(json!({ "toolCallId": "a", "title": "`ls`", "kind": "execute" }))
                    }
                    "forbidden title" => permission(
                        json!({ "toolCallId": "b", "title": "`git push -f`", "kind": "execute" }),
                    ),
                    "fetch" => permission(
                        json!({ "toolCallId": "c", "title": "Fetch", "kind": "fetch",
                        "rawInput": { "url": "https://example.com/a" } }),
                    ),
                    "several files" => {
                        let cwd = std::env::current_dir().unwrap();
                        permission(
                            json!({ "toolCallId": "d", "title": "Read", "kind": "read", "locations": [
                            { "path": cwd.join("open.txt") }, { "path": cwd.join("secret/key") }] }),
                        );
                    }
                    text if text.starts_with("write ") || text.starts_with("read ") => {
                        let (verb, name) = text.split_once(' ').unwrap();
                        let path = std::env::current_dir().unwrap().join(name);
                        for _ in 0..2 {
                            let answer = ask(
                                &format!("fs/{verb}_text_file"),
                                json!({ "path": path, "content": "x" }),
                            );
                            match answer["error"]["code"].as_i64() {
                                Some(code) => say(&format!("{code} ")),
                                None => say("ok "),
                            }
                        }
                    }
                    "needs terminal" if tried => say("signed in"),
                    "needs terminal" => {
                        tried = true;
                        out(
                            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": "Authentication required" } }),
                        );
                        continue;
                    }
                    text if text.starts_with("see ") => {
                        let links = &frame["params"]["prompt"].as_array().unwrap()[1..];
                        assert!(links.iter().all(|l| l["type"] == "resource_link"));
                        let first = links[0]["name"].as_str().unwrap();
                        say(&format!("{} links, {first}", links.len()));
                    }
                    "show" => {
                        let chunk = |content: Value| json!({ "sessionUpdate": "agent_message_chunk", "content": content });
                        update(chunk(
                            json!({ "type": "resource_link", "name": "The docs", "uri": "https://example.com/a" }),
                        ));
                        update(chunk(
                            json!({ "type": "image", "mimeType": "image/png", "data": "cGljdHVyZQ==" }),
                        ));
                    }
                    "title" => say(&format!("called {title}")),
                    "withdraw" => {
                        out(acp_turn("acp-1").pop().unwrap());
                        out(
                            json!({ "jsonrpc": "2.0", "method": "$/cancel_request", "params": { "requestId": 77 } }),
                        );
                        let answer = lines.next().unwrap();
                        say(&format!("taken back {}", answer["error"]["code"]));
                    }
                    "needs sign-in" if !signed_in => {
                        out(
                            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": "Authentication required" } }),
                        );
                        continue;
                    }
                    "needs sign-in" => say(&format!("signed in, mode {mode}")),
                    "mode" => say(&format!("mode {mode}")),
                    "form" => {
                        let answer = ask(
                            "elicitation/create",
                            json!({ "mode": "form", "message": "Which one?", "requestedSchema": {
                                "type": "object", "properties": { "color": { "type": "string", "enum": ["Red", "Blue"] } },
                                "required": ["color"] } }),
                        );
                        say(&answer["result"].to_string());
                    }
                    "plans" => {
                        let plan = |id: &str, text: &str| {
                            json!({ "sessionUpdate": "plan_update", "plan": { "type": "items", "planId": id,
                                "entries": [{ "content": text, "priority": "high", "status": "pending" }] } })
                        };
                        update(plan("1", "one"));
                        update(plan("2", "two"));
                        update(json!({ "sessionUpdate": "plan_removed", "planId": "1" }));
                        update(
                            json!({ "sessionUpdate": "notice", "severity": "warning", "title": "Slow", "description": "The server is busy." }),
                        );
                    }
                    "fail" => {
                        update(
                            json!({ "sessionUpdate": "tool_call", "toolCallId": "f", "title": "work", "kind": "other", "status": "in_progress" }),
                        );
                        out(
                            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32603, "message": "overloaded" } }),
                        );
                        continue;
                    }
                    "run" => {
                        acp_turn("acp-1").into_iter().for_each(out);
                        let mut answer = lines.next().unwrap();
                        if answer["method"] == "session/cancel" {
                            reason = "cancelled";
                            answer = lines.next().unwrap();
                        }
                        let outcome = &answer["result"]["outcome"];
                        if outcome["optionId"] == "no" {
                            out(
                                json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": "acp-1",
                                "update": { "sessionUpdate": "tool_call_update", "toolCallId": "t", "status": "failed" } } }),
                            );
                        }
                        say(&format!(
                            "picked {}",
                            outcome["optionId"]
                                .as_str()
                                .unwrap_or(outcome["outcome"].as_str().unwrap())
                        ));
                    }
                    "files" => {
                        let mut write = |id: i64, path: std::path::PathBuf| {
                            out(
                                json!({ "jsonrpc": "2.0", "id": id, "method": "fs/write_text_file",
                                "params": { "sessionId": "acp-1", "path": path, "content": "x" } }),
                            );
                            lines.next().unwrap()["error"].is_null()
                        };
                        let cwd = std::env::current_dir().unwrap();
                        let (inside, outside) = (
                            write(1, cwd.join("in.txt")),
                            write(2, cwd.join("../out.txt")),
                        );
                        say(&format!(
                            "inside {}, outside {}",
                            if inside { "ok" } else { "refused" },
                            if outside { "ok" } else { "refused" }
                        ));
                    }
                    "folders" => {
                        let path = std::path::Path::new(roots[0].as_str().unwrap()).join("acp.txt");
                        out(
                            json!({ "jsonrpc": "2.0", "id": 9, "method": "fs/write_text_file",
                            "params": { "sessionId": "acp-1", "path": path, "content": "x" } }),
                        );
                        lines.next().unwrap();
                        say(&roots.to_string());
                    }
                    "browse" => say(&use_tool(&browser, "browser", &BROWSED)),
                    "app" => say(&use_tool(&browser, debil_core::tui::NAME, &APP)),
                    _ => say("hello"),
                }
                reply(json!({ "stopReason": reason }));
            }
            _ => {}
        }
    }
}
