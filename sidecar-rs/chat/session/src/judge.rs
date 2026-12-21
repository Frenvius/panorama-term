use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use crate::{DriverCommand, DriverSession, PermissionDecision, PermissionMode, SessionEvent};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Deny(String),
    Ask,
}

#[derive(Debug, Clone)]
pub struct JudgeRequest {
    pub tool: String,
    pub input: String,
    pub user_request: Option<String>,
}

pub type PermissionJudge = Arc<dyn Fn(&JudgeRequest) -> Verdict + Send + Sync>;

// Tools whose answer belongs to the user even in auto mode.
const USER_ONLY_TOOLS: &[&str] = &["ExitPlanMode"];

struct JudgeState {
    mode: PermissionMode,
    user_request: Option<String>,
    generation: u64,
}

#[derive(Clone)]
pub(crate) struct JudgeHandle {
    state: Arc<Mutex<JudgeState>>,
}

impl JudgeHandle {
    // The CLI never runs its own auto mode here: it runs acceptEdits and every remaining ask comes to the judge.
    pub(crate) fn cli_mode(&self, mode: PermissionMode) -> PermissionMode {
        self.state.lock().unwrap().mode = mode;
        cli_mode(mode)
    }

    pub(crate) fn record_request(&self, text: &str) {
        self.state.lock().unwrap().user_request = Some(text.to_owned());
    }
}

pub fn cli_mode(mode: PermissionMode) -> PermissionMode {
    match mode {
        PermissionMode::Auto => PermissionMode::AcceptEdits,
        other => other,
    }
}

impl DriverSession {
    // `mode` is the mode the user picked; the driver must have been started with `cli_mode(mode)`.
    pub fn with_permission_judge(mut self, judge: PermissionJudge, mode: PermissionMode) -> Self {
        let state = Arc::new(Mutex::new(JudgeState { mode, user_request: None, generation: 0 }));
        let (tx, rx) = mpsc::channel();
        let source = std::mem::replace(&mut self.events, rx);
        let commands = self.commands.clone();
        let shared = state.clone();
        thread::spawn(move || {
            for event in source {
                match &event {
                    SessionEvent::PermissionRequested { title, detail, .. } => {
                        let guard = shared.lock().unwrap();
                        if guard.mode == PermissionMode::Auto && !USER_ONLY_TOOLS.contains(&title.as_str()) {
                            let request = JudgeRequest {
                                tool: title.clone(),
                                input: detail.clone(),
                                user_request: guard.user_request.clone(),
                            };
                            let generation = guard.generation;
                            drop(guard);
                            spawn_verdict(VerdictJob {
                                judge: judge.clone(),
                                request,
                                event,
                                generation,
                                state: shared.clone(),
                                commands: commands.clone(),
                                events: tx.clone(),
                            });
                            continue;
                        }
                    }
                    SessionEvent::TurnCompleted { .. } | SessionEvent::TurnInterrupted | SessionEvent::Exited { .. } => {
                        shared.lock().unwrap().generation += 1;
                    }
                    _ => {}
                }
                if tx.send(event).is_err() {
                    break;
                }
            }
        });
        self.judge = Some(JudgeHandle { state });
        self
    }
}

struct VerdictJob {
    judge: PermissionJudge,
    request: JudgeRequest,
    event: SessionEvent,
    generation: u64,
    state: Arc<Mutex<JudgeState>>,
    commands: Sender<DriverCommand>,
    events: Sender<SessionEvent>,
}

fn spawn_verdict(job: VerdictJob) {
    thread::spawn(move || {
        let verdict = (job.judge)(&job.request);
        if job.state.lock().unwrap().generation != job.generation {
            return;
        }
        let SessionEvent::PermissionRequested { request_id, .. } = &job.event else {
            return;
        };
        let (decision, message) = match verdict {
            Verdict::Ask => {
                let _ = job.events.send(job.event);
                return;
            }
            Verdict::Allow => (PermissionDecision::Allow, None),
            Verdict::Deny(reason) => (
                PermissionDecision::Deny,
                Some(format!("Auto mode blocked this action: {reason}. Take a safer route or ask the user.")),
            ),
        };
        let _ = job.commands.send(DriverCommand::ResolvePermission {
            request_id: request_id.clone(),
            decision,
            mode: None,
            message,
        });
    });
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::{TurnSelection, UserInput};

    const WAIT: Duration = Duration::from_secs(2);

    struct Harness {
        session: DriverSession,
        events: Sender<SessionEvent>,
        commands: mpsc::Receiver<DriverCommand>,
    }

    fn harness(verdict: Verdict, mode: PermissionMode) -> Harness {
        let (event_tx, event_rx) = mpsc::channel();
        let (command_tx, command_rx) = mpsc::channel();
        let judge: PermissionJudge = Arc::new(move |_| verdict.clone());
        let session = DriverSession::new(event_rx, command_tx).with_permission_judge(judge, mode);
        Harness { session, events: event_tx, commands: command_rx }
    }

    fn bash_request() -> SessionEvent {
        SessionEvent::PermissionRequested {
            request_id: "perm-1".into(),
            call_id: None,
            kind: crate::ToolKind::Command,
            title: "Bash".into(),
            detail: r#"{"command":"cargo build"}"#.into(),
        }
    }

    fn input(mode: PermissionMode) -> UserInput {
        UserInput {
            text: "build it".into(),
            images: Vec::new(),
            selection: TurnSelection { model: None, effort: None, permission_mode: mode, fast: false },
        }
    }

    #[test]
    fn allow_resolves_without_reaching_the_user() {
        let h = harness(Verdict::Allow, PermissionMode::Auto);
        h.events.send(bash_request()).unwrap();
        let command = h.commands.recv_timeout(WAIT).unwrap();
        assert!(matches!(command, DriverCommand::ResolvePermission { decision: PermissionDecision::Allow, .. }));
        assert!(h.session.events.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn deny_carries_the_reason_to_the_agent() {
        let h = harness(Verdict::Deny("wipes the disk".into()), PermissionMode::Auto);
        h.events.send(bash_request()).unwrap();
        let DriverCommand::ResolvePermission { decision, message, .. } = h.commands.recv_timeout(WAIT).unwrap() else {
            panic!("expected a permission answer");
        };
        assert_eq!(decision, PermissionDecision::Deny);
        assert!(message.unwrap().contains("wipes the disk"));
    }

    #[test]
    fn ask_forwards_the_request_to_the_user() {
        let h = harness(Verdict::Ask, PermissionMode::Auto);
        h.events.send(bash_request()).unwrap();
        assert!(matches!(h.session.events.recv_timeout(WAIT).unwrap(), SessionEvent::PermissionRequested { .. }));
        assert!(h.commands.try_recv().is_err());
    }

    #[test]
    fn other_modes_and_plan_approval_skip_the_judge() {
        let h = harness(Verdict::Allow, PermissionMode::Ask);
        h.events.send(bash_request()).unwrap();
        assert!(matches!(h.session.events.recv_timeout(WAIT).unwrap(), SessionEvent::PermissionRequested { .. }));

        let h = harness(Verdict::Allow, PermissionMode::Auto);
        let mut plan = bash_request();
        if let SessionEvent::PermissionRequested { title, .. } = &mut plan {
            *title = "ExitPlanMode".into();
        }
        h.events.send(plan).unwrap();
        assert!(matches!(h.session.events.recv_timeout(WAIT).unwrap(), SessionEvent::PermissionRequested { .. }));
    }

    #[test]
    fn auto_turns_run_the_cli_in_accept_edits() {
        let h = harness(Verdict::Allow, PermissionMode::Ask);
        h.session.send(input(PermissionMode::Auto)).unwrap();
        let DriverCommand::Send(sent) = h.commands.recv_timeout(WAIT).unwrap() else {
            panic!("expected a send");
        };
        assert_eq!(sent.selection.permission_mode, PermissionMode::AcceptEdits);
        h.events.send(bash_request()).unwrap();
        assert!(matches!(h.commands.recv_timeout(WAIT).unwrap(), DriverCommand::ResolvePermission { .. }));
    }
}
