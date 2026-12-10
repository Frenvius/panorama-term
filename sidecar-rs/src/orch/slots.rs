use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

static AI_IN_FLIGHT: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();

fn in_flight() -> &'static Mutex<HashMap<String, u32>> {
    AI_IN_FLIGHT.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn ai_in_flight(provider_id: &str) -> u32 {
    *in_flight().lock().unwrap_or_else(|e| e.into_inner()).get(provider_id).unwrap_or(&0)
}

pub struct SlotGuard {
    provider_id: String,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        let mut map = in_flight().lock().unwrap_or_else(|e| e.into_inner());
        let count = map.entry(self.provider_id.clone()).or_insert(0);
        *count = count.saturating_sub(1);
        if *count == 0 {
            map.remove(&self.provider_id);
        }
    }
}

pub fn try_acquire(provider_id: &str, free: u32) -> Option<SlotGuard> {
    let mut map = in_flight().lock().unwrap_or_else(|e| e.into_inner());
    let count = map.entry(provider_id.to_string()).or_insert(0);
    if *count >= free {
        return None;
    }
    *count += 1;
    Some(SlotGuard { provider_id: provider_id.to_string() })
}
