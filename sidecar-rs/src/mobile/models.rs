use chat_session::{Effort, Provider, SessionId};
use serde_json::{json, Value};

use super::{agent_effort, agent_status, blocking, lookup, patch_canvas_tile, ui};
use crate::chat_sessions::{manager, provider_models, SelectionPatch};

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

struct Options {
    models: Vec<Value>,
    model: Option<String>,
    effort: Value,
}

async fn load_models(provider: Provider) -> Result<(Vec<Value>, Option<String>), String> {
    let mut entry = blocking(move || Ok(provider_models(provider))).await?;
    let models = match entry["models"].take() {
        Value::Array(models) => models,
        _ => Vec::new(),
    };
    Ok((models, entry["defaultModel"].as_str().map(str::to_string)))
}

async fn terminal_options(tile_id: &str) -> Result<Options, String> {
    let agent = super::read_binding_rec(tile_id).ok_or("tile has no agent")?;
    if agent["agent"] != "claude" {
        return Err("the model can only be changed on Claude terminals".into());
    }
    let models = terminal_models(load_models(Provider::Claude).await?.0);
    let session = lookup(tile_id).ok_or("tile has exited")?;
    let state = session.agent_state.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let model = state["model"].as_str().filter(|raw| !raw.is_empty()).map(|raw| {
        let id = known_id(&models, raw);
        let long = state["contextWindow"].as_u64().is_some_and(|window| window >= 1_000_000);
        if long && OPTIONAL_LONG_CONTEXT.contains(&id.as_str()) { format!("{id}{LONG_CONTEXT}") } else { id }
    });
    Ok(Options { models, model, effort: agent_effort(tile_id) })
}

async fn chat_options(session_id: SessionId) -> Result<Options, String> {
    let session = manager()
        .and_then(|mgr| mgr.session(session_id))
        .ok_or("open this chat on the desktop first")?;
    let (models, default_model) = load_models(session.provider).await?;
    let model = session.model.as_deref().map(|raw| known_id(&models, raw)).or(default_model);
    Ok(Options { models, model, effort: session.effort.map_or(Value::Null, |effort| json!(effort.as_str())) })
}

async fn load(tile_id: &str, chat: Option<SessionId>) -> Result<Options, String> {
    match chat {
        Some(session_id) => chat_options(session_id).await,
        None => terminal_options(tile_id).await,
    }
}

pub(super) async fn options(tile_id: &str, chat: Option<SessionId>) -> Result<Value, String> {
    let options = load(tile_id, chat).await?;
    Ok(json!({ "models": options.models, "model": options.model, "effort": options.effort }))
}

pub(super) async fn select(tile_id: &str, chat: Option<SessionId>, p: &Value) -> Result<(), String> {
    let model = p["model"].as_str();
    let effort = p["effort"].as_str();
    if model.is_none() && effort.is_none() {
        return Err("missing model or effort".into());
    }
    let options = load(tile_id, chat).await?;
    let target = model.or(options.model.as_deref()).and_then(|id| find(&options.models, id));
    if model.is_some() && target.is_none() {
        return Err("unknown model".into());
    }
    if let Some(effort) = effort {
        if !target.is_some_and(|entry| supports_effort(entry, effort)) {
            return Err("this model does not support that effort".into());
        }
    }
    let Some(session_id) = chat else { return select_in_terminal(tile_id, model, effort) };
    let kept = effort
        .or(options.effort.as_str())
        .filter(|level| target.is_none_or(|entry| supports_effort(entry, level)));
    let patch = SelectionPatch {
        model: model.map(str::to_string),
        effort: kept.and_then(Effort::from_str_opt),
        keep_fast: model.is_none() || target.is_some_and(|entry| entry["fast"] == true),
    };
    let session = manager().ok_or("chat sessions unavailable")?.select(session_id, patch)?;
    let selection = json!({
        "provider": session.provider,
        "account": session.account,
        "model": session.model,
        "effort": session.effort,
        "permissionMode": session.permission_mode.unwrap_or(chat_session::PermissionMode::Ask),
        "fast": session.fast,
    });
    if ui::set_tile_selection(tile_id, &selection) {
        return Ok(());
    }
    // The session already has the choice; without a desktop there is no tile to keep in step.
    if let Err(e) = patch_canvas_tile(tile_id, |tile| tile["chatSelection"] = selection.clone()).await {
        eprintln!("[mobile] chat tile {tile_id}: selection not saved on the canvas: {e}");
    }
    Ok(())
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
