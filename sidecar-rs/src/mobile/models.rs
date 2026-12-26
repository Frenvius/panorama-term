use std::path::Path;

use chat_session::{AgentSelection, Effort, PermissionMode, Provider, SessionId};
use serde_json::{json, Value};

use super::{agent_effort, agent_status, lookup, patch_canvas_tile, ui};
use crate::chat_sessions::{default_account, manager, providers};

const LONG_CONTEXT: &str = "[1m]";
const OPTIONAL_LONG_CONTEXT: &[&str] = &["claude-opus-4-6", "claude-sonnet-4-6"];
const ULTRACODE: &str = "ultracode";

fn find<'a>(models: &'a [Value], id: &str) -> Option<&'a Value> {
    models.iter().find(|model| model["id"] == id)
}

fn supports_effort(model: &Value, effort: &str) -> bool {
    model["efforts"].as_array().is_some_and(|list| list.iter().any(|level| level == effort))
}

// The CLI reports ids with a context suffix the catalog does not list.
fn known_id(models: &[Value], raw: &str) -> String {
    if find(models, raw).is_some() {
        return raw.to_string();
    }
    let base = raw.split('[').next().unwrap_or(raw);
    find(models, base).map_or_else(|| raw.to_string(), |_| base.to_string())
}

// The terminal CLI takes what a chat session does not: context variants and the ultracode level.
fn terminal_models(models: Vec<Value>) -> Vec<Value> {
    let mut out = Vec::new();
    for mut model in models {
        if let Some(efforts) = model["efforts"].as_array_mut() {
            if efforts.iter().any(|level| level == "xhigh") {
                efforts.push(json!(ULTRACODE));
            }
        }
        let id = model["id"].as_str().unwrap_or_default().to_string();
        if !OPTIONAL_LONG_CONTEXT.contains(&id.as_str()) {
            out.push(model);
            continue;
        }
        let label = model["label"].as_str().unwrap_or(&id).to_string();
        let mut long = model.clone();
        long["id"] = json!(format!("{id}{LONG_CONTEXT}"));
        long["label"] = json!(format!("{label} \u{00b7} 1M"));
        model["label"] = json!(format!("{label} \u{00b7} 200k"));
        out.push(model);
        out.push(long);
    }
    out
}

fn models_of(entry: &Value) -> &[Value] {
    entry["models"].as_array().map_or(&[], Vec::as_slice)
}

fn entry_for(entries: &[Value], provider: Provider) -> Option<&Value> {
    entries.iter().find(|entry| entry["provider"] == json!(provider))
}

struct Options {
    providers: Vec<Value>,
    provider: Provider,
    model: Option<String>,
    effort: Value,
}

impl Options {
    fn models(&self, provider: Provider) -> &[Value] {
        entry_for(&self.providers, provider).map_or(&[], models_of)
    }
}

async fn terminal_options(tile_id: &str) -> Result<Options, String> {
    let agent = super::read_binding_rec(tile_id).ok_or("tile has no agent")?;
    if agent["agent"] != "claude" {
        return Err("the model can only be changed on Claude terminals".into());
    }
    let mut entry = entry_for(&providers().await, Provider::Claude).cloned().ok_or("no models found")?;
    let models = terminal_models(models_of(&entry).to_vec());
    let session = lookup(tile_id).ok_or("tile has exited")?;
    let state = session.agent_state.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let model = state["model"].as_str().filter(|raw| !raw.is_empty()).map(|raw| {
        let id = known_id(&models, raw);
        let long = state["contextWindow"].as_u64().is_some_and(|window| window >= 1_000_000);
        if long && OPTIONAL_LONG_CONTEXT.contains(&id.as_str()) { format!("{id}{LONG_CONTEXT}") } else { id }
    });
    entry["models"] = Value::Array(models);
    Ok(Options { providers: vec![entry], provider: Provider::Claude, model, effort: agent_effort(tile_id) })
}

async fn chat_options(session_id: SessionId) -> Result<Options, String> {
    let next = manager()
        .and_then(|mgr| mgr.next_selection(session_id))
        .ok_or("open this chat on the desktop first")?;
    let providers = providers().await;
    let entry = entry_for(&providers, next.provider).cloned().unwrap_or_default();
    let default_model = entry["defaultModel"].as_str().map(str::to_string);
    let model = next.model.as_deref().map(|raw| known_id(models_of(&entry), raw)).or(default_model);
    Ok(Options { providers, provider: next.provider, model, effort: json!(next.effort) })
}

pub(super) async fn options(tile_id: &str, chat: Option<SessionId>) -> Result<Value, String> {
    let options = match chat {
        Some(session_id) => chat_options(session_id).await?,
        None => terminal_options(tile_id).await?,
    };
    let providers: Vec<Value> = options
        .providers
        .iter()
        .filter(|entry| !models_of(entry).is_empty())
        .map(|entry| json!({ "provider": entry["provider"], "label": entry["label"], "models": entry["models"] }))
        .collect();
    Ok(json!({
        "models": options.models(options.provider),
        "providers": providers,
        "provider": options.provider,
        "model": options.model,
        "effort": options.effort,
    }))
}

pub(super) async fn select(tile_id: &str, chat: Option<SessionId>, p: &Value) -> Result<(), String> {
    let model = p["model"].as_str();
    let effort = p["effort"].as_str();
    if model.is_none() && effort.is_none() {
        return Err("missing model or effort".into());
    }
    let options = match chat {
        Some(session_id) => chat_options(session_id).await?,
        None => terminal_options(tile_id).await?,
    };
    let provider = match &p["provider"] {
        Value::Null => options.provider,
        raw => serde_json::from_value(raw.clone()).map_err(|_| "unknown provider")?,
    };
    if provider != options.provider && model.is_none() {
        return Err("pick a model of the new provider".into());
    }
    let target = model.or(options.model.as_deref()).and_then(|id| find(options.models(provider), id));
    if model.is_some() && target.is_none() {
        return Err("unknown model".into());
    }
    if let Some(effort) = effort {
        if !target.is_some_and(|entry| supports_effort(entry, effort)) {
            return Err("this model does not support that effort".into());
        }
    }
    let Some(session_id) = chat else { return select_in_terminal(tile_id, model, effort) };
    let mut selection = base_selection(session_id, provider, &options)?;
    if let Some(model) = model {
        selection.model = Some(model.to_string());
        selection.fast = selection.fast && target.is_some_and(|entry| entry["fast"] == true);
    }
    selection.effort = effort
        .or(options.effort.as_str())
        .filter(|level| target.is_none_or(|entry| supports_effort(entry, level)))
        .and_then(Effort::from_str_opt);
    manager().ok_or("chat sessions unavailable")?.select(session_id, selection.clone())?;
    save_on_desktop(tile_id, &selection).await;
    Ok(())
}

fn base_selection(session_id: SessionId, provider: Provider, options: &Options) -> Result<AgentSelection, String> {
    let mgr = manager().ok_or("chat sessions unavailable")?;
    let next = mgr.next_selection(session_id).ok_or("open this chat on the desktop first")?;
    if next.provider == provider {
        return Ok(next);
    }
    let session = mgr.session(session_id).ok_or("open this chat on the desktop first")?;
    let account = if session.provider == provider { session.account } else { default_account(provider, Path::new(&session.cwd)) };
    let modes = entry_for(&options.providers, provider).map(|entry| entry["permissionModes"].clone()).unwrap_or_default();
    let allowed = modes.as_array().is_some_and(|modes| modes.contains(&json!(next.permission_mode)));
    let permission_mode = if allowed { next.permission_mode } else { PermissionMode::Ask };
    Ok(AgentSelection { provider, account, permission_mode, ..next })
}

async fn save_on_desktop(tile_id: &str, selection: &AgentSelection) {
    let selection = json!({
        "provider": selection.provider,
        "account": selection.account_for_provider(),
        "model": selection.model,
        "effort": selection.effort,
        "permissionMode": selection.permission_mode,
        "fast": selection.fast,
    });
    if ui::set_tile_selection(tile_id, &selection) {
        return;
    }
    // The session already has the choice; without a desktop there is no tile to keep in step.
    if let Err(e) = patch_canvas_tile(tile_id, |tile| tile["chatSelection"] = selection.clone()).await {
        eprintln!("[mobile] chat tile {tile_id}: selection not saved on the canvas: {e}");
    }
}

fn select_in_terminal(tile_id: &str, model: Option<&str>, effort: Option<&str>) -> Result<(), String> {
    if agent_status(tile_id) == "waiting" {
        return Err("answer the open question first".into());
    }
    if let Some(model) = model {
        crate::send_to_tile(tile_id, &format!("/model {model}"))?;
    }
    if let Some(effort) = effort {
        crate::send_to_tile(tile_id, &format!("/effort {effort}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Vec<Value> {
        vec![
            json!({ "id": "claude-opus-5-6", "label": "Opus 5.6", "efforts": ["low", "xhigh"] }),
            json!({ "id": "claude-sonnet-4-6", "label": "Sonnet 4.6", "efforts": ["low"] }),
        ]
    }

    #[test]
    fn known_id_drops_a_suffix_the_catalog_does_not_list() {
        assert_eq!(known_id(&catalog(), "claude-opus-5-6[1m]"), "claude-opus-5-6");
        assert_eq!(known_id(&catalog(), "other[1m]"), "other[1m]");
    }

    #[test]
    fn terminal_models_add_context_variants_and_ultracode() {
        let models = terminal_models(catalog());
        let ids: Vec<_> = models.iter().map(|m| m["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["claude-opus-5-6", "claude-sonnet-4-6", "claude-sonnet-4-6[1m]"]);
        assert!(supports_effort(&models[0], "ultracode"));
        assert!(!supports_effort(&models[1], "ultracode"));
    }
}
