use crate::app_config::AppType;
use crate::provider::{Provider, UsageScript};
use crate::services::relay::{RelayModelsSyncResult, RelaySyncResult};
use crate::services::ProviderService;
use crate::settings::CustomEndpoint;
use crate::store::AppState;
use serde_json::{json, Value};
use tauri::State;

const RELAY_PROVIDER_TYPE: &str = "newapi_relay";
const RELAY_API_FORMAT: &str = "openai_chat";
const RELAY_USAGE_TEMPLATE: &str = "newapi";

#[tauri::command(rename_all = "camelCase")]
pub async fn relay_login_and_sync(
    state: State<'_, AppState>,
    username: String,
    password: String,
    persist_codex_provider: Option<bool>,
) -> Result<RelaySyncResult, String> {
    let result = crate::services::relay::login_and_sync(&username, &password).await?;
    if persist_codex_provider.unwrap_or(true) {
        persist_current_codex_relay_provider(state.inner(), &result)?;
    }
    Ok(result)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn relay_sync_models(
    base_url: String,
    api_key: String,
    access_token: Option<String>,
    user_id: Option<String>,
) -> Result<RelayModelsSyncResult, String> {
    crate::services::relay::sync_models(
        &base_url,
        &api_key,
        access_token.as_deref(),
        user_id.as_deref(),
    )
    .await
}

fn persist_current_codex_relay_provider(
    state: &AppState,
    result: &RelaySyncResult,
) -> Result<(), String> {
    let current_id = ProviderService::current(state, AppType::Codex).map_err(|e| e.to_string())?;
    if current_id.trim().is_empty() {
        return Ok(());
    }

    let Some(mut provider) = state
        .db
        .get_provider_by_id(&current_id, AppType::Codex.as_str())
        .map_err(|e| e.to_string())?
    else {
        return Ok(());
    };

    if provider
        .meta
        .as_ref()
        .and_then(|meta| meta.provider_type.as_deref())
        != Some(RELAY_PROVIDER_TYPE)
    {
        return Ok(());
    }

    apply_relay_sync_result(&mut provider, result)?;
    ProviderService::update(state, AppType::Codex, None, provider).map_err(|e| e.to_string())?;
    Ok(())
}

fn apply_relay_sync_result(
    provider: &mut Provider,
    result: &RelaySyncResult,
) -> Result<(), String> {
    let base_url = result.base_url.trim().trim_end_matches('/').to_string();
    let openai_base_url = to_openai_base_url(&base_url);
    let selected_model = select_relay_model(provider, result);
    let current_config = provider
        .settings_config
        .get("config")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let config = build_relay_codex_config(
        current_config,
        &provider.name,
        &openai_base_url,
        &selected_model,
        &result.api_key,
    )?;

    if !provider.settings_config.is_object() {
        provider.settings_config = json!({});
    }
    let settings = provider
        .settings_config
        .as_object_mut()
        .ok_or_else(|| "Codex provider settingsConfig 不是对象".to_string())?;

    let mut auth = settings.get("auth").cloned().unwrap_or_else(|| json!({}));
    if !auth.is_object() {
        auth = json!({});
    }
    auth.as_object_mut()
        .expect("auth object")
        .insert("OPENAI_API_KEY".to_string(), json!(result.api_key));
    settings.insert("auth".to_string(), auth);
    settings.insert("config".to_string(), json!(config));
    settings.insert(
        "modelCatalog".to_string(),
        json!({ "models": order_relay_models(result, &selected_model) }),
    );

    provider.website_url = Some(base_url.clone());
    if let Some(username) = result
        .account
        .username
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        provider.notes = Some(format!("New API: {}", username.trim()));
    }

    let usage_script = build_relay_usage_script(provider, result, &base_url);
    let meta = provider.meta.get_or_insert_with(Default::default);
    meta.provider_type = Some(RELAY_PROVIDER_TYPE.to_string());
    meta.api_format = Some(RELAY_API_FORMAT.to_string());
    meta.relay_user_id = result
        .account
        .user_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string);
    meta.relay_base_url = Some(base_url.clone());
    meta.relay_account = Some(json!(result.account));
    meta.endpoint_auto_select = Some(true);
    meta.usage_script = Some(usage_script);
    meta.custom_endpoints.insert(
        openai_base_url.clone(),
        CustomEndpoint {
            url: openai_base_url,
            added_at: chrono::Utc::now().timestamp_millis(),
            last_used: None,
        },
    );

    Ok(())
}

fn build_relay_usage_script(
    provider: &Provider,
    result: &RelaySyncResult,
    base_url: &str,
) -> UsageScript {
    let existing = provider
        .meta
        .as_ref()
        .and_then(|meta| meta.usage_script.as_ref());
    UsageScript {
        enabled: true,
        language: existing
            .map(|script| script.language.clone())
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "javascript".to_string()),
        code: existing
            .map(|script| script.code.clone())
            .unwrap_or_default(),
        timeout: existing.and_then(|script| script.timeout).or(Some(10)),
        api_key: existing.and_then(|script| script.api_key.clone()),
        base_url: Some(base_url.to_string()),
        access_token: Some(if result.access_token.trim().is_empty() {
            result.api_key.clone()
        } else {
            result.access_token.clone()
        }),
        user_id: result
            .account
            .user_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToString::to_string),
        template_type: Some(RELAY_USAGE_TEMPLATE.to_string()),
        auto_query_interval: existing
            .and_then(|script| script.auto_query_interval)
            .or(Some(5)),
        coding_plan_provider: existing.and_then(|script| script.coding_plan_provider.clone()),
    }
}

fn build_relay_codex_config(
    current_config: &str,
    provider_name: &str,
    openai_base_url: &str,
    selected_model: &str,
    api_key: &str,
) -> Result<String, String> {
    let seed = if current_config.trim().is_empty() {
        format!(
            "model_provider = \"custom\"\nmodel = {}\nmodel_reasoning_effort = \"high\"\ndisable_response_storage = true\n\n[model_providers.custom]\nname = {}\nbase_url = {}\nwire_api = \"chat\"\nrequires_openai_auth = true\n",
            toml_string(selected_model),
            toml_string(provider_name),
            toml_string(openai_base_url),
        )
    } else {
        current_config.to_string()
    };
    let with_base =
        crate::codex_config::update_codex_toml_field(&seed, "base_url", openai_base_url)?;
    let with_wire = crate::codex_config::update_codex_toml_field(&with_base, "wire_api", "chat")?;
    let with_model =
        crate::codex_config::update_codex_toml_field(&with_wire, "model", selected_model)?;
    crate::codex_config::set_codex_experimental_bearer_token(&with_model, api_key)
        .map_err(|e| e.to_string())
}

fn select_relay_model(provider: &Provider, result: &RelaySyncResult) -> String {
    let available = result
        .models
        .iter()
        .map(|model| model.model.trim())
        .filter(|model| !model.is_empty())
        .collect::<std::collections::HashSet<_>>();
    let current = provider
        .settings_config
        .get("config")
        .and_then(|value| value.as_str())
        .and_then(extract_codex_model)
        .filter(|model| available.contains(model.as_str()));
    current.unwrap_or_else(|| {
        result
            .models
            .first()
            .map(|model| model.model.trim().to_string())
            .filter(|model| !model.is_empty())
            .unwrap_or_else(|| "gpt-5.5".to_string())
    })
}

fn extract_codex_model(config_text: &str) -> Option<String> {
    config_text
        .parse::<toml::Value>()
        .ok()?
        .get("model")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(ToString::to_string)
}

fn order_relay_models(result: &RelaySyncResult, selected_model: &str) -> Vec<Value> {
    let mut models = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for model in &result.models {
        let model_id = model.model.trim();
        if model_id.is_empty() || model_id != selected_model || !seen.insert(model_id.to_string()) {
            continue;
        }
        models.push(relay_model_to_value(model));
    }
    for model in &result.models {
        let model_id = model.model.trim();
        if model_id.is_empty() || !seen.insert(model_id.to_string()) {
            continue;
        }
        models.push(relay_model_to_value(model));
    }
    models
}

fn relay_model_to_value(model: &crate::services::relay::RelayCatalogModel) -> Value {
    let mut value = json!({ "model": model.model.trim() });
    if let Some(display_name) = model
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        value["displayName"] = json!(display_name);
    }
    if let Some(context_window) = model.context_window {
        value["contextWindow"] = json!(context_window);
    }
    value
}

fn to_openai_base_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/v1") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/v1")
    }
}

fn toml_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}
