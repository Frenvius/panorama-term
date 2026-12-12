use std::time::Duration;

use chat_session::{ContextUsageInfo, Provider};

pub const IDLE_COMPACT_DELAY: Duration = Duration::from_secs(4 * 60 + 30);
pub const CONTEXT_RATIO_THRESHOLD: f64 = 0.5;

pub fn context_above_threshold(context: Option<&ContextUsageInfo>) -> bool {
    context.is_some_and(|info| {
        info.window_tokens.is_some_and(|window| {
            window > 0 && (info.used_tokens as f64) > window as f64 * CONTEXT_RATIO_THRESHOLD
        })
    })
}

pub fn should_arm(enabled: bool, provider: Provider, context: Option<&ContextUsageInfo>) -> bool {
    enabled && provider == Provider::Claude && context_above_threshold(context)
}

pub fn timer_expired(elapsed: Duration, delay: Duration) -> bool {
    elapsed >= delay
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(used: u64, window: Option<u64>) -> ContextUsageInfo {
        ContextUsageInfo {
            used_tokens: used,
            window_tokens: window,
        }
    }

    #[test]
    fn context_above_threshold_needs_a_known_window_over_half() {
        let high = context(101_000, Some(200_000));
        let exact_half = context(100_000, Some(200_000));
        let unknown_window = context(150_000, None);
        let zero_window = context(50_000, Some(0));
        assert!(context_above_threshold(Some(&high)));
        assert!(!context_above_threshold(Some(&exact_half)));
        assert!(!context_above_threshold(Some(&unknown_window)));
        assert!(!context_above_threshold(Some(&zero_window)));
        assert!(!context_above_threshold(None));
    }

    #[test]
    fn arming_requires_opt_in_claude_and_high_context() {
        let high = context(150_000, Some(200_000));
        assert!(should_arm(true, Provider::Claude, Some(&high)));
        assert!(!should_arm(false, Provider::Claude, Some(&high)));
        assert!(!should_arm(true, Provider::Codex, Some(&high)));
        assert!(!should_arm(true, Provider::Antigravity, Some(&high)));
        assert!(!should_arm(true, Provider::Claude, None));
    }

    #[test]
    fn timer_expires_at_the_delay_with_an_injected_clock() {
        let delay = IDLE_COMPACT_DELAY;
        assert!(!timer_expired(Duration::from_secs(269), delay));
        assert!(timer_expired(Duration::from_secs(270), delay));
        assert!(timer_expired(Duration::from_secs(600), delay));
    }
}