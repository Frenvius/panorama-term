use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use chat_session::{
    AgentSelection, Driver, DriverCommand, DriverError, DriverSession, PermissionMode, Provider,
    SessionEvent, SessionId, SessionStatus, StartRequest, TurnRequest, TurnSelection,
};
use sidecar::chat_sessions::{ChatSessions, DriverStarter, OpenRequest};

#[derive(Clone, Debug, PartialEq)]
struct StartCall {
    provider: Provider,
    account: Option<String>,
    resume: Option<String>,
}

#[derive(Clone, Debug)]
struct FakeInput {
    provider: Provider,
    text: String,
}

#[derive(Default)]
struct FakeState {
    starts: Mutex<Vec<StartCall>>,
    inputs: Mutex<Vec<FakeInput>>,
    interrupts: Mutex<usize>,
    released: Mutex<bool>,
}

struct FakeDriver {
    state: Arc<FakeState>,
    provider: Provider,
    start_events: Vec<SessionEvent>,
    hold: bool,
}

impl Driver for FakeDriver {
    fn start(&self, _request: StartRequest) -> Result<DriverSession, DriverError> {
        let (events_tx, events_rx) = mpsc::channel();
        let (command_tx, command_rx) = mpsc::channel();
        let state = self.state.clone();
        let provider = self.provider;
        let start_events = self.start_events.clone();
        let hold = self.hold;
        thread::Builder::new()
            .name("fake-driver".to_string())
            .spawn(move || run_fake(command_rx, events_tx, state, provider, start_events, hold))
            .map_err(|error| DriverError::Unavailable(error.to_string()))?;
        Ok(DriverSession::new(events_rx, command_tx))
    }
}

fn run_fake(
    commands_rx: mpsc::Receiver<DriverCommand>,
    events_tx: mpsc::Sender<SessionEvent>,
    state: Arc<FakeState>,
    provider: Provider,
    start_events: Vec<SessionEvent>,
    hold: bool,
) {
    for event in start_events {
        if events_tx.send(event).is_err() {
            return;
        }
    }
    while let Ok(command) = commands_rx.recv() {
        match command {
            DriverCommand::Send(input) => {
                state.inputs.lock().unwrap().push(FakeInput {
                    provider,
                    text: input.text.clone(),
                });
                let event = SessionEvent::UserMessage {
                    text: input.text.clone(),
                    images: Vec::new(),
                };
                if events_tx.send(event).is_err() {
                    return;
                }
                if events_tx.send(SessionEvent::TurnStarted).is_err() {
                    return;
                }
                if hold {
                    loop {
                        if *state.released.lock().unwrap() {
                            break;
                        }
                        match commands_rx.recv_timeout(Duration::from_millis(5)) {
                            Ok(DriverCommand::Interrupt) => {
                                *state.interrupts.lock().unwrap() += 1;
                                if events_tx.send(SessionEvent::TurnInterrupted).is_err() {
                                    return;
                                }
                            }
                            Ok(DriverCommand::Shutdown) => return,
                            Ok(_) => {}
                            Err(_) => {}
                        }
                    }
                }
                if events_tx
                    .send(SessionEvent::TurnCompleted {
                        usage: None,
                        cost_usd: None,
                    })
                    .is_err()
                {
                    return;
                }
            }
            DriverCommand::Interrupt => {
                *state.interrupts.lock().unwrap() += 1;
                if events_tx.send(SessionEvent::TurnInterrupted).is_err() {
                    return;
                }
            }
            DriverCommand::Compact => {
                if events_tx.send(SessionEvent::TurnStarted).is_err() {
                    return;
                }
                if events_tx
                    .send(SessionEvent::TurnCompleted {
                        usage: None,
                        cost_usd: None,
                    })
                    .is_err()
                {
                    return;
                }
            }
            DriverCommand::ResolvePermission { .. } => {}
            DriverCommand::Steer(_) => {}
            DriverCommand::AnswerQuestion { .. } => {}
            DriverCommand::RollbackConversation { .. } => {}
            DriverCommand::Mcp(_) => {}
            DriverCommand::Shutdown => break,
        }
    }
}

fn session_started(id: &str, model: &str) -> SessionEvent {
    SessionEvent::SessionStarted {
        provider_session_id: id.to_string(),
        model: Some(model.to_string()),
    }
}

fn fake_starter(
    state: Arc<FakeState>,
    claude_thread: Option<&'static str>,
    codex_thread: Option<&'static str>,
    claude_hold: bool,
) -> DriverStarter {
    Arc::new(move |provider: Provider, account: Option<&str>, request: StartRequest| {
        state.starts.lock().unwrap().push(StartCall {
            provider,
            account: account.map(str::to_string),
            resume: request.resume.clone(),
        });
        let (start_events, hold) = match provider {
            Provider::Claude => (
                claude_thread
                    .map(|id| session_started(id, "sonnet"))
                    .into_iter()
                    .collect(),
                claude_hold,
            ),
            Provider::Codex => (
                codex_thread
                    .map(|id| session_started(id, "gpt-5"))
                    .into_iter()
                    .collect(),
                false,
            ),
            Provider::Antigravity | Provider::Custom => (Vec::new(), false),
        };
        Ok(FakeDriver {
            state: state.clone(),
            provider,
            start_events,
            hold,
        }
        .start(request)?)
    })
}

fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "panorama-chat-sessions-{name}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn selection(provider: Provider, account: Option<&str>) -> AgentSelection {
    AgentSelection {
        provider,
        account: account.map(str::to_string),
        model: None,
        effort: None,
        permission_mode: PermissionMode::Ask,
        fast: false,
    }
}

fn turn(provider: Provider, account: Option<&str>, text: &str) -> TurnRequest {
    TurnRequest {
        text: text.to_string(),
        images: Vec::new(),
        provider,
        account: account.map(str::to_string),
        selection: TurnSelection {
            model: None,
            effort: None,
            permission_mode: PermissionMode::Ask,
            fast: false,
        },
    }
}

async fn wait_until(condition: impl Fn() -> bool) {
    for _ in 0..400 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("condition was not met within 10s");
}

fn status_of(mgr: &Arc<ChatSessions>, id: SessionId) -> SessionStatus {
    mgr.list()
        .into_iter()
        .find(|session| session.id == id)
        .map(|session| session.status)
        .unwrap_or(SessionStatus::Idle)
}

// A new session is idle before its first turn starts, so status alone cannot tell that a turn ended.
fn first_turn_done(mgr: &Arc<ChatSessions>, id: SessionId, cwd: PathBuf) -> bool {
    let stored = mgr
        .open(OpenRequest {
            session_id: Some(id),
            cwd,
            tile_id: None,
            selection: None,
            resume: None,
            after_seq: None,
        })
        .unwrap();
    stored.events.iter().any(|stored| matches!(stored.event, SessionEvent::TurnCompleted { .. }))
        && status_of(mgr, id) == SessionStatus::Idle
}

#[tokio::test]
async fn chat_sessions_queue_flushes_through_restart_and_resume() {
    let dir = test_dir("queue");
    let state = Arc::new(FakeState::default());
    let mgr = ChatSessions::open_with_starter(
        dir.clone(),
        fake_starter(state.clone(), Some("claude-thread-1"), None, true),
    )
    .unwrap();

    let outcome = mgr
        .open(OpenRequest {
            session_id: None,
            cwd: dir.join("cwd"),
            tile_id: None,
            selection: Some(selection(Provider::Claude, Some("acct-a"))),
            resume: None,
            after_seq: None,
        })
        .unwrap();
    let id = outcome.session.id;

    mgr.send(id, turn(Provider::Claude, Some("acct-a"), "one")).unwrap();
    wait_until(|| {
        status_of(&mgr, id) == SessionStatus::Running
            && state.inputs.lock().unwrap().len() == 1
    })
    .await;

    mgr.send(id, turn(Provider::Claude, Some("acct-b"), "two")).unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(state.inputs.lock().unwrap().len(), 1, "second turn must stay queued");
    assert_eq!(state.starts.lock().unwrap().len(), 1, "no restart while busy");

    *state.released.lock().unwrap() = true;
    wait_until(|| {
        state.starts.lock().unwrap().len() == 2 && state.inputs.lock().unwrap().len() == 2
    })
    .await;

    let starts = state.starts.lock().unwrap();
    assert_eq!(starts[1].provider, Provider::Claude);
    assert_eq!(starts[1].account.as_deref(), Some("acct-b"));
    assert_eq!(starts[1].resume.as_deref(), Some("claude-thread-1"));
    let inputs = state.inputs.lock().unwrap();
    assert_eq!(inputs[1].text, "two");
    drop(starts);
    drop(inputs);

    mgr.stop(id).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn chat_sessions_interrupt_reaches_driver_and_idles_session() {
    let dir = test_dir("interrupt");
    let state = Arc::new(FakeState::default());
    let mgr = ChatSessions::open_with_starter(
        dir.clone(),
        fake_starter(state.clone(), Some("claude-thread-1"), None, true),
    )
    .unwrap();

    let outcome = mgr
        .open(OpenRequest {
            session_id: None,
            cwd: dir.join("cwd"),
            tile_id: None,
            selection: Some(selection(Provider::Claude, None)),
            resume: None,
            after_seq: None,
        })
        .unwrap();
    let id = outcome.session.id;

    mgr.send(id, turn(Provider::Claude, None, "one")).unwrap();
    wait_until(|| {
        status_of(&mgr, id) == SessionStatus::Running
            && state.inputs.lock().unwrap().len() == 1
    })
    .await;

    mgr.interrupt(id).unwrap();
    wait_until(|| {
        *state.interrupts.lock().unwrap() == 1 && status_of(&mgr, id) == SessionStatus::Idle
    })
    .await;

    *state.released.lock().unwrap() = true;
    mgr.stop(id).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn chat_sessions_provider_switch_parks_thread_and_seeds_handoff() {
    let dir = test_dir("switch");
    let state = Arc::new(FakeState::default());
    let mgr = ChatSessions::open_with_starter(
        dir.clone(),
        fake_starter(
            state.clone(),
            Some("claude-thread-1"),
            Some("codex-thread-1"),
            false,
        ),
    )
    .unwrap();

    let outcome = mgr
        .open(OpenRequest {
            session_id: None,
            cwd: dir.join("cwd"),
            tile_id: None,
            selection: Some(selection(Provider::Claude, None)),
            resume: None,
            after_seq: None,
        })
        .unwrap();
    let id = outcome.session.id;

    mgr.send(id, turn(Provider::Claude, None, "one")).unwrap();
    wait_until(|| {
        first_turn_done(&mgr, id, dir.join("cwd"))
            && mgr
                .list()
                .into_iter()
                .find(|session| session.id == id)
                .and_then(|session| session.provider_session_id)
                .as_deref()
                == Some("claude-thread-1")
    })
    .await;

    mgr.send(id, turn(Provider::Codex, None, "two")).unwrap();
    wait_until(|| {
        state.inputs.lock().unwrap().iter().any(|input| input.provider == Provider::Codex)
    })
    .await;

    let session = mgr
        .list()
        .into_iter()
        .find(|session| session.id == id)
        .unwrap();
    assert_eq!(session.provider, Provider::Codex);
    assert_eq!(
        session.parked_threads,
        vec![chat_session::ParkedThread {
            provider: Provider::Claude,
            provider_session_id: "claude-thread-1".to_string(),
            synced_events: 4,
        }]
    );

    let codex_input = {
        let inputs = state.inputs.lock().unwrap();
        inputs
            .iter()
            .find(|input| input.provider == Provider::Codex)
            .cloned()
            .unwrap()
    };
    assert!(codex_input.text.starts_with("[Conversation handoff]"));
    assert!(codex_input.text.contains("This conversation continued from Claude"));
    assert!(codex_input.text.contains("User: one"));
    assert!(codex_input.text.ends_with("User message:\ntwo"));

    let starts = state.starts.lock().unwrap();
    let codex_start = starts
        .iter()
        .find(|start| start.provider == Provider::Codex)
        .unwrap();
    assert_eq!(codex_start.resume, None);

    mgr.stop(id).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn chat_sessions_snapshot_carries_commands_context_subagents_and_shells() {
    let dir = test_dir("metadata");
    let state = Arc::new(FakeState::default());
    let starter: DriverStarter = Arc::new(move |provider, _account, _request| {
        let start_events = vec![
            SessionEvent::CommandsAvailable {
                commands: vec![chat_session::SlashCommandInfo {
                    name: "/help".to_string(),
                    description: Some("Show help".to_string()),
                    argument_hint: None,
                }],
            },
            SessionEvent::ContextUsage {
                used_tokens: 1200,
                window_tokens: Some(200000),
            },
            SessionEvent::SubagentsChanged {
                subagents: vec![chat_session::SubagentInfo {
                    id: "s1".to_string(),
                    description: "scan the repo".to_string(),
                    status: chat_session::SubagentStatus::Running,
                }],
            },
            SessionEvent::ShellsChanged {
                shells: vec![chat_session::ShellInfo {
                    id: "sh1".to_string(),
                    command: "sleep 1 && echo ok".to_string(),
                    status: chat_session::ShellStatus::Running,
                    output_file: None,
                }],
            },
        ];
        let (events_tx, events_rx) = mpsc::channel();
        let (command_tx, command_rx) = mpsc::channel();
        let fake_state = state.clone();
        thread::Builder::new()
            .name("fake-driver".to_string())
            .spawn(move || {
                run_fake(command_rx, events_tx, fake_state, provider, start_events, false)
            })
            .map_err(|error| DriverError::Unavailable(error.to_string()))?;
        Ok(DriverSession::new(events_rx, command_tx))
    });
    let mgr = ChatSessions::open_with_starter(dir.clone(), starter).unwrap();

    let outcome = mgr
        .open(OpenRequest {
            session_id: None,
            cwd: dir.join("cwd"),
            tile_id: None,
            selection: Some(selection(Provider::Claude, None)),
            resume: None,
            after_seq: None,
        })
        .unwrap();
    let id = outcome.session.id;

    mgr.send(id, turn(Provider::Claude, None, "one")).unwrap();

    wait_until(|| {
        mgr.list()
            .into_iter()
            .find(|session| session.id == id)
            .is_some_and(|session| {
                !session.commands.is_empty()
                    && session.context.is_some()
                    && !session.subagents.is_empty()
                    && !session.shells.is_empty()
            })
    })
    .await;

    let session = mgr
        .list()
        .into_iter()
        .find(|session| session.id == id)
        .unwrap();
    assert_eq!(session.commands[0].name, "/help");
    assert_eq!(
        session.context,
        Some(chat_session::ContextUsageInfo {
            used_tokens: 1200,
            window_tokens: Some(200000),
        })
    );
    assert_eq!(session.subagents[0].id, "s1");
    assert_eq!(session.shells[0].command, "sleep 1 && echo ok");

    mgr.stop(id).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]
async fn chat_sessions_open_with_after_seq_replays_only_the_gap() {
    let dir = test_dir("cursor");
    let state = Arc::new(FakeState::default());
    let mgr = ChatSessions::open_with_starter(
        dir.clone(),
        fake_starter(state.clone(), None, None, false),
    )
    .unwrap();

    let outcome = mgr
        .open(OpenRequest {
            session_id: None,
            cwd: dir.join("cwd"),
            tile_id: None,
            selection: Some(selection(Provider::Claude, None)),
            resume: None,
            after_seq: None,
        })
        .unwrap();
    let id = outcome.session.id;

    mgr.send(id, turn(Provider::Claude, None, "one")).unwrap();
    wait_until(|| first_turn_done(&mgr, id, dir.join("cwd"))).await;

    let full = mgr
        .open(OpenRequest {
            session_id: Some(id),
            cwd: dir.join("cwd"),
            tile_id: None,
            selection: None,
            resume: None,
            after_seq: None,
        })
        .unwrap();
    assert!(full.full);
    assert_eq!(full.events.len(), 3);

    let gap = mgr
        .open(OpenRequest {
            session_id: Some(id),
            cwd: dir.join("cwd"),
            tile_id: None,
            selection: None,
            resume: None,
            after_seq: Some(1),
        })
        .unwrap();
    assert!(!gap.full);
    assert_eq!(
        gap.events.iter().map(|event| event.seq).collect::<Vec<u64>>(),
        vec![2, 3]
    );

    let fresh = mgr
        .open(OpenRequest {
            session_id: Some(id),
            cwd: dir.join("cwd"),
            tile_id: None,
            selection: None,
            resume: None,
            after_seq: Some(3),
        })
        .unwrap();
    assert!(!fresh.full);
    assert!(fresh.events.is_empty());

    mgr.stop(id).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
