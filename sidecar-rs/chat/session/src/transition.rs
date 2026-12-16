use crate::{Effort, Provider};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationState {
    pub provider: Provider,
    pub account: Option<String>,
    pub effort: Option<Effort>,
    pub live: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestedTurn {
    pub provider: Provider,
    pub account: Option<String>,
    pub effort: Option<Effort>,
    pub has_previous_thread: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    Send,
    RestartAndResume,
    Handoff,
    ResumePreviousProvider,
}

pub fn decide_transition(current: &ConversationState, requested: &RequestedTurn) -> Transition {
    if current.provider != requested.provider {
        return if requested.has_previous_thread {
            Transition::ResumePreviousProvider
        } else {
            Transition::Handoff
        };
    }
    let account_changed = current.account != requested.account;
    let effort_changed = matches!(current.provider, Provider::Claude | Provider::Custom) && current.effort != requested.effort;
    if current.live && (account_changed || effort_changed) {
        return Transition::RestartAndResume;
    }
    Transition::Send
}

#[cfg(test)]
mod tests {
    use super::*;

    fn current(provider: Provider, live: bool) -> ConversationState {
        ConversationState {
            provider,
            account: Some("a".into()),
            effort: Some(Effort::High),
            live,
        }
    }

    fn requested(provider: Provider) -> RequestedTurn {
        RequestedTurn {
            provider,
            account: Some("a".into()),
            effort: Some(Effort::High),
            has_previous_thread: false,
        }
    }

    #[test]
    fn transition_table() {
        let cases = [
            (
                "same everything",
                current(Provider::Claude, true),
                requested(Provider::Claude),
                Transition::Send,
            ),
            (
                "account changed while live",
                current(Provider::Claude, true),
                RequestedTurn {
                    account: Some("b".into()),
                    ..requested(Provider::Claude)
                },
                Transition::RestartAndResume,
            ),
            (
                "account changed while not live",
                current(Provider::Claude, false),
                RequestedTurn {
                    account: Some("b".into()),
                    ..requested(Provider::Claude)
                },
                Transition::Send,
            ),
            (
                "claude effort changed",
                current(Provider::Claude, true),
                RequestedTurn {
                    effort: Some(Effort::Low),
                    ..requested(Provider::Claude)
                },
                Transition::RestartAndResume,
            ),
            (
                "codex effort changed is per turn",
                current(Provider::Codex, true),
                RequestedTurn {
                    effort: Some(Effort::Low),
                    ..requested(Provider::Codex)
                },
                Transition::Send,
            ),
            (
                "provider changed",
                current(Provider::Claude, true),
                requested(Provider::Codex),
                Transition::Handoff,
            ),
            (
                "provider changed while not live",
                current(Provider::Claude, false),
                requested(Provider::Antigravity),
                Transition::Handoff,
            ),
            (
                "provider changed back to a known thread",
                current(Provider::Codex, true),
                RequestedTurn {
                    has_previous_thread: true,
                    ..requested(Provider::Claude)
                },
                Transition::ResumePreviousProvider,
            ),
        ];
        for (name, state, request, expected) in cases {
            assert_eq!(decide_transition(&state, &request), expected, "{name}");
        }
    }
}
