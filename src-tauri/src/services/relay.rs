use reqwest::header::{
    HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE, COOKIE, SET_COOKIE, USER_AGENT,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const TIMEOUT_SECS: u64 = 20;
const QUOTA_UNIT: f64 = 500000.0;
const DEFAULT_RELAY_BASE_URL: &str = "http://8.163.86.104:3000";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayCatalogModel {
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayAccountInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quota: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_quota: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelaySyncResult {
    pub base_url: String,
    pub api_key: String,
    pub access_token: String,
    pub account: RelayAccountInfo,
    pub models: Vec<RelayCatalogModel>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayModelsSyncResult {
    pub base_url: String,
    pub models: Vec<RelayCatalogModel>,
}

struct RelayLoginSession {
    body: Value,
    cookie_header: Option<String>,
}

pub async fn login_and_sync(username: &str, password: &str) -> Result<RelaySyncResult, String> {
    let base_url = normalize_base_url(DEFAULT_RELAY_BASE_URL)?;
    let username = username.trim();
    let password = password.trim();
    if username.is_empty() || password.is_empty() {
        return Err("请输入中转站账号和密码".to_string());
    }

    let client = crate::proxy::http_client::get();
    let login_session = post_login(&client, &base_url, username, password).await?;
    let login_json = &login_session.body;
    ensure_success(login_json)?;

    let access_token = extract_first_string(
        login_json,
        &[
            &["data", "access_token"],
            &["data", "accessToken"],
            &["data", "token"],
            &["access_token"],
            &["accessToken"],
            &["token"],
        ],
    )
    .or_else(|| find_named_string(login_json, &["access_token", "accessToken", "token"]));

    let mut account = RelayAccountInfo {
        user_id: extract_user_id(login_json),
        username: extract_first_string(
            login_json,
            &[
                &["data", "username"],
                &["data", "display_name"],
                &["data", "name"],
                &["username"],
                &["name"],
            ],
        ),
        group: extract_first_string(
            login_json,
            &[&["data", "group"], &["data", "aff_group"], &["group"]],
        ),
        quota: None,
        used_quota: None,
        remaining: None,
    };

    if let Ok(self_json) = get_user_self(
        &client,
        &base_url,
        access_token.as_deref(),
        login_session.cookie_header.as_deref(),
        account.user_id.as_deref(),
    )
    .await
    {
        if account.user_id.is_none() {
            account.user_id = extract_user_id(&self_json);
        }
        if account.username.is_none() {
            account.username = extract_first_string(
                &self_json,
                &[
                    &["data", "username"],
                    &["data", "display_name"],
                    &["data", "name"],
                    &["username"],
                    &["name"],
                ],
            );
        }
        if account.group.is_none() {
            account.group = extract_first_string(
                &self_json,
                &[&["data", "group"], &["data", "aff_group"], &["group"]],
            );
        }
        let quota = extract_number(&self_json, &[&["data", "quota"], &["quota"]]);
        let used_quota = extract_number(
            &self_json,
            &[
                &["data", "used_quota"],
                &["data", "usedQuota"],
                &["used_quota"],
                &["usedQuota"],
            ],
        );
        let balance = extract_number(&self_json, &[&["data", "balance"], &["balance"]]);
        account.quota = quota;
        account.used_quota = used_quota;
        account.remaining = balance.or_else(|| quota.map(|q| q / QUOTA_UNIT));
    }

    let mut api_key = None;
    let mut models = Vec::new();
    let existing_api_keys = fetch_existing_api_keys(
        &client,
        &base_url,
        access_token.as_deref(),
        login_session.cookie_header.as_deref(),
        account.user_id.as_deref(),
        access_token.as_deref().unwrap_or(""),
    )
    .await;

    for candidate in existing_api_keys {
        if is_masked_api_key(&candidate) {
            continue;
        }
        match fetch_models(&client, &base_url, &candidate, account.user_id.as_deref()).await {
            Ok(candidate_models) if !candidate_models.is_empty() => {
                api_key = Some(candidate);
                models = candidate_models;
                break;
            }
            Ok(_) => {
                api_key.get_or_insert(candidate);
            }
            Err(err) if is_auth_error(&err) => {
                log::warn!("[Relay] saved API key is not authorized: {err}");
            }
            Err(err) => {
                log::warn!("[Relay] saved API key model probe failed: {err}");
                api_key.get_or_insert(candidate);
            }
        }
    }

    if api_key.is_none() {
        let created_key = create_api_key(
            &client,
            &base_url,
            access_token.as_deref(),
            login_session.cookie_header.as_deref(),
            account.user_id.as_deref(),
            &account,
            access_token.as_deref().unwrap_or(""),
        )
        .await?;
        if is_masked_api_key(&created_key) {
            return Err("中转站返回了脱敏 API Key，请重新登录后再试".to_string());
        }
        match fetch_models(&client, &base_url, &created_key, account.user_id.as_deref()).await {
            Ok(created_models) => {
                models = created_models;
                api_key = Some(created_key);
            }
            Err(err) if is_auth_error(&err) => {
                return Err(format!("新 API Key 验证失败: {err}"));
            }
            Err(err) => {
                log::warn!("[Relay] created API key model probe failed: {err}");
                api_key = Some(created_key);
            }
        }
    }

    if models.is_empty() {
        models = fetch_models_with_session(
            &client,
            &base_url,
            access_token.as_deref(),
            login_session.cookie_header.as_deref(),
            account.user_id.as_deref(),
        )
        .await
        .unwrap_or_default();
    }

    let api_key = api_key.ok_or_else(|| "登录成功，但没有读取到可用 API Key".to_string())?;

    Ok(RelaySyncResult {
        base_url,
        api_key,
        access_token: access_token.unwrap_or_default(),
        account,
        models,
    })
}

pub async fn sync_models(
    base_url: &str,
    api_key: &str,
    access_token: Option<&str>,
    user_id: Option<&str>,
) -> Result<RelayModelsSyncResult, String> {
    let base_url = normalize_base_url(base_url)?;
    let api_key = api_key.trim();
    if api_key.is_empty() {
        return Err("未找到已保存的中转站 API Key，请重新登录中转站".to_string());
    }
    if is_masked_api_key(api_key) {
        return Err("已保存的中转站 API Key 是脱敏值，请重新登录/刷新 Key".to_string());
    }

    let client = crate::proxy::http_client::get();
    let key_models = fetch_models(&client, &base_url, api_key, user_id).await;
    if let Err(err) = &key_models {
        if is_auth_error(err) {
            return Err("已保存的中转站 API Key 无效，请重新登录/刷新 Key".to_string());
        }
    }
    let mut models = key_models.unwrap_or_default();
    if models.is_empty() {
        models = fetch_models_with_session(&client, &base_url, access_token, None, user_id)
            .await
            .unwrap_or_default();
    }
    if models.is_empty() {
        return Err("没有读取到可用模型".to_string());
    }

    Ok(RelayModelsSyncResult { base_url, models })
}
fn normalize_base_url(raw: &str) -> Result<String, String> {
    let mut trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("请输入中转站地址".to_string());
    }
    if trimmed.to_ascii_lowercase().ends_with("/v1") {
        trimmed = &trimmed[..trimmed.len() - 3];
        trimmed = trimmed.trim_end_matches('/');
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| "中转站地址格式不正确".to_string())?;
    match parsed.scheme() {
        "http" | "https" => Ok(trimmed.to_string()),
        _ => Err("中转站地址必须以 http:// 或 https:// 开头".to_string()),
    }
}

async fn post_login(
    client: &reqwest::Client,
    base_url: &str,
    username: &str,
    password: &str,
) -> Result<RelayLoginSession, String> {
    let url = format!("{base_url}/api/user/login");
    let mut json_variants = vec![
        json!({ "username": username, "password": password }),
        json!({ "email": username, "password": password }),
        json!({ "username": username, "password": password, "remember": true }),
        json!({ "email": username, "password": password, "remember": true }),
    ];
    if username.contains('@') {
        json_variants.reverse();
    }

    let mut last_error = None;
    for body in json_variants {
        let response = client
            .post(&url)
            .headers(default_headers())
            .json(&body)
            .timeout(Duration::from_secs(TIMEOUT_SECS))
            .send()
            .await
            .map_err(|e| format!("登录请求失败: {e}"))?;
        let status = response.status();
        let cookie_header = collect_cookie_header(response.headers());
        let text = response.text().await.unwrap_or_default();
        if !status.is_success() {
            last_error = Some(format!("登录失败: HTTP {status} {}", truncate(&text)));
            continue;
        }
        let json: Value =
            serde_json::from_str(&text).map_err(|e| format!("登录响应不是有效 JSON: {e}"))?;
        if is_failed_response(&json) {
            last_error =
                Some(response_message(&json).unwrap_or_else(|| "账号或密码错误".to_string()));
            continue;
        }
        return Ok(RelayLoginSession {
            body: json,
            cookie_header,
        });
    }

    let mut form_variants = vec![
        vec![("username", username), ("password", password)],
        vec![("email", username), ("password", password)],
    ];
    if username.contains('@') {
        form_variants.reverse();
    }
    for form in form_variants {
        let response = client
            .post(&url)
            .headers(base_headers())
            .form(&form)
            .timeout(Duration::from_secs(TIMEOUT_SECS))
            .send()
            .await
            .map_err(|e| format!("登录请求失败: {e}"))?;
        let status = response.status();
        let cookie_header = collect_cookie_header(response.headers());
        let text = response.text().await.unwrap_or_default();
        if !status.is_success() {
            last_error = Some(format!("登录失败: HTTP {status} {}", truncate(&text)));
            continue;
        }
        let json: Value =
            serde_json::from_str(&text).map_err(|e| format!("登录响应不是有效 JSON: {e}"))?;
        if is_failed_response(&json) {
            last_error =
                Some(response_message(&json).unwrap_or_else(|| "账号或密码错误".to_string()));
            continue;
        }
        return Ok(RelayLoginSession {
            body: json,
            cookie_header,
        });
    }
    Err(last_error.unwrap_or_else(|| "登录失败".to_string()))
}
async fn get_user_self(
    client: &reqwest::Client,
    base_url: &str,
    access_token: Option<&str>,
    cookie_header: Option<&str>,
    user_id: Option<&str>,
) -> Result<Value, String> {
    let url = format!("{base_url}/api/user/self");
    let response = client
        .get(url)
        .headers(session_headers(access_token, cookie_header, user_id))
        .timeout(Duration::from_secs(TIMEOUT_SECS))
        .send()
        .await
        .map_err(|e| format!("读取账号信息失败: {e}"))?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "读取账号信息失败: HTTP {status} {}",
            truncate(&text)
        ));
    }
    serde_json::from_str(&text).map_err(|e| format!("账号信息响应不是有效 JSON: {e}"))
}

async fn fetch_existing_api_keys(
    client: &reqwest::Client,
    base_url: &str,
    access_token: Option<&str>,
    cookie_header: Option<&str>,
    user_id: Option<&str>,
    exclude_token: &str,
) -> Vec<String> {
    let candidates = [
        format!("{base_url}/api/token/?p=0&size=100"),
        format!("{base_url}/api/token/?page=1&size=100"),
        format!("{base_url}/api/token/"),
        format!("{base_url}/api/token"),
        format!("{base_url}/api/user/token"),
    ];

    for url in candidates {
        let response = client
            .get(url)
            .headers(session_headers(access_token, cookie_header, user_id))
            .timeout(Duration::from_secs(TIMEOUT_SECS))
            .send()
            .await;
        let Ok(response) = response else {
            continue;
        };
        if !response.status().is_success() {
            continue;
        }
        let Ok(json) = response.json::<Value>().await else {
            continue;
        };

        let mut keys = extract_api_keys(&json, exclude_token);
        for token_id in extract_token_ids(&json) {
            if let Some(key) = fetch_token_key_by_id(
                client,
                base_url,
                access_token,
                cookie_header,
                user_id,
                &token_id,
                exclude_token,
            )
            .await
            {
                keys.push(key);
            }
        }

        keys.retain(|key| !is_masked_api_key(key));
        keys.sort_by_key(|key| !(key.starts_with("sk-") || key.starts_with("sk_")));
        keys.dedup();
        if !keys.is_empty() {
            return keys;
        }
    }
    Vec::new()
}

async fn fetch_token_key_by_id(
    client: &reqwest::Client,
    base_url: &str,
    access_token: Option<&str>,
    cookie_header: Option<&str>,
    user_id: Option<&str>,
    token_id: &str,
    exclude_token: &str,
) -> Option<String> {
    let token_id = token_id.trim();
    if token_id.is_empty() {
        return None;
    }
    let url = format!("{base_url}/api/token/{token_id}/key");
    let response = client
        .post(url)
        .headers(session_headers(access_token, cookie_header, user_id))
        .timeout(Duration::from_secs(TIMEOUT_SECS))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let json = response.json::<Value>().await.ok()?;
    extract_api_key(&json, exclude_token).filter(|key| !is_masked_api_key(key))
}

fn extract_token_ids(value: &Value) -> Vec<String> {
    let mut ids = Vec::new();
    collect_token_ids(value, &mut ids);
    ids.sort();
    ids.dedup();
    ids
}

fn collect_token_ids(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            let looks_like_token = map.contains_key("key")
                || (map.contains_key("name")
                    && (map.contains_key("remain_quota")
                        || map.contains_key("remainQuota")
                        || map.contains_key("unlimited_quota")
                        || map.contains_key("unlimitedQuota")
                        || map.contains_key("expired_time")
                        || map.contains_key("expiredTime")
                        || map.contains_key("used_quota")
                        || map.contains_key("usedQuota")));
            if looks_like_token {
                if let Some(id) = map.get("id").and_then(value_to_id_string) {
                    out.push(id);
                }
            }
            for child in map.values() {
                collect_token_ids(child, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_token_ids(item, out);
            }
        }
        _ => {}
    }
}

fn value_to_id_string(value: &Value) -> Option<String> {
    match value {
        Value::Number(number) => number.as_i64().map(|id| id.to_string()),
        Value::String(text) => text.trim().parse::<i64>().ok().map(|id| id.to_string()),
        _ => None,
    }
}
async fn create_api_key(
    client: &reqwest::Client,
    base_url: &str,
    access_token: Option<&str>,
    cookie_header: Option<&str>,
    user_id: Option<&str>,
    account: &RelayAccountInfo,
    exclude_token: &str,
) -> Result<String, String> {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    let token_name = format!("cc-switch-codex-{now_secs}");
    let quota = token_quota(account);
    let bodies = [
        json!({
            "name": token_name,
            "remain_quota": quota,
            "expired_time": -1,
            "unlimited_quota": false,
            "model_limits_enabled": false,
            "model_limits": ""
        }),
        json!({
            "name": token_name,
            "remainQuota": quota,
            "expiredTime": -1,
            "unlimitedQuota": false
        }),
        json!({ "name": token_name, "remain_quota": quota, "expired_time": -1 }),
        json!({ "name": token_name }),
    ];
    let urls = [
        format!("{base_url}/api/token/"),
        format!("{base_url}/api/token"),
    ];
    let mut last_error = None;

    for url in urls {
        for body in &bodies {
            let response = client
                .post(&url)
                .headers(session_headers(access_token, cookie_header, user_id))
                .json(body)
                .timeout(Duration::from_secs(TIMEOUT_SECS))
                .send()
                .await
                .map_err(|e| format!("创建 API Key 失败: {e}"))?;
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            if !status.is_success() {
                last_error = Some(format!("HTTP {status} {}", truncate(&text)));
                continue;
            }
            let json: Value = serde_json::from_str(&text)
                .map_err(|e| format!("创建 API Key 响应不是有效 JSON: {e}"))?;
            if is_failed_response(&json) {
                last_error = response_message(&json);
                continue;
            }
            if let Some(key) = extract_api_key(&json, exclude_token) {
                return Ok(key);
            }

            let refreshed_keys = fetch_existing_api_keys(
                client,
                base_url,
                access_token,
                cookie_header,
                user_id,
                exclude_token,
            )
            .await;
            if let Some(key) = refreshed_keys
                .into_iter()
                .find(|key| !is_masked_api_key(key))
            {
                return Ok(key);
            }
            last_error = Some("创建成功，但响应中没有返回 API Key".to_string());
        }
    }

    Err(format!(
        "登录成功，但无法创建新的 API Key: {}",
        last_error.unwrap_or_else(|| "未知错误".to_string())
    ))
}

fn token_quota(account: &RelayAccountInfo) -> i64 {
    let remaining = account.remaining.unwrap_or(100.0).max(1.0);
    let quota = (remaining * QUOTA_UNIT).round() as i64;
    quota.clamp(QUOTA_UNIT as i64, 1_000_000_000)
}

async fn fetch_models(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    user_id: Option<&str>,
) -> Result<Vec<RelayCatalogModel>, String> {
    let candidates = [
        format!("{base_url}/v1/models"),
        format!("{base_url}/api/user/models"),
        format!("{base_url}/api/models"),
    ];
    let mut last_error = None;
    for url in candidates {
        let response = client
            .get(url)
            .headers(auth_headers(api_key, user_id))
            .timeout(Duration::from_secs(TIMEOUT_SECS))
            .send()
            .await
            .map_err(|e| format!("读取模型列表失败: {e}"))?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        if !status.is_success() {
            last_error = Some(format!("HTTP {status} {}", truncate(&text)));
            continue;
        }
        let json: Value =
            serde_json::from_str(&text).map_err(|e| format!("模型列表响应不是有效 JSON: {e}"))?;
        let models = parse_models(&json);
        if !models.is_empty() {
            return Ok(models);
        }
        last_error = Some("模型列表为空".to_string());
    }
    Err(last_error.unwrap_or_else(|| "模型列表为空".to_string()))
}

async fn fetch_models_with_session(
    client: &reqwest::Client,
    base_url: &str,
    access_token: Option<&str>,
    cookie_header: Option<&str>,
    user_id: Option<&str>,
) -> Result<Vec<RelayCatalogModel>, String> {
    let candidates = [
        format!("{base_url}/v1/models"),
        format!("{base_url}/api/user/models"),
        format!("{base_url}/api/models"),
    ];
    let mut last_error = None;
    for url in candidates {
        let response = client
            .get(url)
            .headers(session_headers(access_token, cookie_header, user_id))
            .timeout(Duration::from_secs(TIMEOUT_SECS))
            .send()
            .await
            .map_err(|e| format!("读取模型列表失败: {e}"))?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        if !status.is_success() {
            last_error = Some(format!("HTTP {status} {}", truncate(&text)));
            continue;
        }
        let json: Value =
            serde_json::from_str(&text).map_err(|e| format!("模型列表响应不是有效 JSON: {e}"))?;
        let models = parse_models(&json);
        if !models.is_empty() {
            return Ok(models);
        }
        last_error = Some("模型列表为空".to_string());
    }
    Err(last_error.unwrap_or_else(|| "模型列表为空".to_string()))
}

fn default_headers() -> HeaderMap {
    let mut headers = base_headers();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers
}

fn base_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    headers.insert(
        USER_AGENT,
        HeaderValue::from_static("cc-switch/relay-login"),
    );
    headers
}
fn auth_headers(token: &str, user_id: Option<&str>) -> HeaderMap {
    session_headers(Some(token), None, user_id)
}

fn session_headers(
    access_token: Option<&str>,
    cookie_header: Option<&str>,
    user_id: Option<&str>,
) -> HeaderMap {
    let mut headers = default_headers();
    if let Some(token) = access_token.and_then(|v| (!v.trim().is_empty()).then_some(v.trim())) {
        if let Ok(value) = HeaderValue::from_str(&format!("Bearer {token}")) {
            headers.insert(AUTHORIZATION, value);
        }
    }
    if let Some(cookie) = cookie_header.and_then(|v| (!v.trim().is_empty()).then_some(v.trim())) {
        if let Ok(value) = HeaderValue::from_str(cookie) {
            headers.insert(COOKIE, value);
        }
    }
    if let Some(user_id) = user_id.and_then(|v| (!v.trim().is_empty()).then_some(v.trim())) {
        if let Ok(value) = HeaderValue::from_str(user_id) {
            headers.insert("New-Api-User", value);
        }
    }
    headers
}

fn collect_cookie_header(headers: &HeaderMap) -> Option<String> {
    let cookies: Vec<String> = headers
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .filter_map(|value| value.split(';').next())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    (!cookies.is_empty()).then(|| cookies.join("; "))
}

fn ensure_success(value: &Value) -> Result<(), String> {
    if is_failed_response(value) {
        return Err(response_message(value).unwrap_or_else(|| "中转站登录失败".to_string()));
    }
    Ok(())
}

fn is_failed_response(value: &Value) -> bool {
    value
        .get("success")
        .and_then(Value::as_bool)
        .is_some_and(|success| !success)
        || value
            .get("code")
            .and_then(Value::as_i64)
            .is_some_and(|code| code != 0 && code != 200)
}

fn response_message(value: &Value) -> Option<String> {
    extract_first_string(
        value,
        &[
            &["message"],
            &["msg"],
            &["error", "message"],
            &["data", "message"],
        ],
    )
}

fn extract_user_id(value: &Value) -> Option<String> {
    extract_first_string(
        value,
        &[
            &["data", "id"],
            &["data", "user_id"],
            &["data", "userId"],
            &["id"],
            &["user_id"],
            &["userId"],
        ],
    )
    .or_else(|| find_named_string(value, &["user_id", "userId", "id"]))
}

fn extract_first_string(value: &Value, paths: &[&[&str]]) -> Option<String> {
    paths
        .iter()
        .find_map(|path| get_path(value, path).and_then(value_to_string))
}

fn extract_number(value: &Value, paths: &[&[&str]]) -> Option<f64> {
    paths
        .iter()
        .find_map(|path| get_path(value, path).and_then(value_to_f64))
}

fn get_path<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = value;
    for part in path {
        current = current.get(*part)?;
    }
    Some(current)
}

fn value_to_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => (!s.trim().is_empty()).then(|| s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn value_to_f64(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn find_named_string(value: &Value, names: &[&str]) -> Option<String> {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if names.iter().any(|name| key.eq_ignore_ascii_case(name)) {
                    if let Some(text) = value_to_string(child) {
                        return Some(text);
                    }
                }
                if let Some(text) = find_named_string(child, names) {
                    return Some(text);
                }
            }
            None
        }
        Value::Array(items) => items.iter().find_map(|item| find_named_string(item, names)),
        _ => None,
    }
}

fn extract_api_key(value: &Value, access_token: &str) -> Option<String> {
    extract_api_keys(value, access_token).into_iter().next()
}

fn extract_api_keys(value: &Value, access_token: &str) -> Vec<String> {
    let mut candidates = Vec::new();
    collect_api_key_candidates(value, access_token, &mut candidates);
    candidates.sort_by_key(|key| !(key.starts_with("sk-") || key.starts_with("sk_")));
    candidates.dedup();
    candidates
}

fn collect_api_key_candidates(value: &Value, access_token: &str, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let lower = key.to_ascii_lowercase();
                let key_like = matches!(
                    lower.as_str(),
                    "key" | "token" | "api_key" | "apikey" | "value"
                ) || lower.ends_with("_key");
                if key_like {
                    if let Some(text) = value_to_string(child) {
                        if text != access_token
                            && text.len() >= 8
                            && !text.contains(' ')
                            && !is_masked_api_key(&text)
                        {
                            out.push(text);
                        }
                    }
                }
                collect_api_key_candidates(child, access_token, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_api_key_candidates(item, access_token, out);
            }
        }
        _ => {}
    }
}

fn is_masked_api_key(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.is_empty()
        || trimmed.contains('*')
        || trimmed.contains('…')
        || trimmed.contains("...")
        || trimmed.eq_ignore_ascii_case("null")
        || trimmed.eq_ignore_ascii_case("undefined")
}

fn is_auth_error(error: &str) -> bool {
    error.contains("HTTP 401") || error.contains("HTTP 403")
}
fn parse_models(value: &Value) -> Vec<RelayCatalogModel> {
    let sources = [
        get_path(value, &["data"]),
        get_path(value, &["models"]),
        get_path(value, &["data", "models"]),
        Some(value),
    ];

    let mut seen = BTreeSet::new();
    let mut models = Vec::new();
    for source in sources.into_iter().flatten() {
        collect_models_from_value(source, &mut seen, &mut models);
        if !models.is_empty() {
            break;
        }
    }
    models.sort_by(|a, b| a.model.cmp(&b.model));
    models
}

fn collect_models_from_value(
    value: &Value,
    seen: &mut BTreeSet<String>,
    models: &mut Vec<RelayCatalogModel>,
) {
    match value {
        Value::Array(items) => {
            for item in items {
                if let Some(model) = parse_model_entry(item) {
                    if seen.insert(model.model.clone()) {
                        models.push(model);
                    }
                }
            }
        }
        Value::Object(map) => {
            for (key, child) in map {
                if matches!(
                    key.as_str(),
                    "object" | "success" | "message" | "msg" | "code"
                ) {
                    continue;
                }
                match child {
                    Value::Array(_) => collect_models_from_value(child, seen, models),
                    Value::Object(_) => {
                        if let Some(model) = parse_model_entry(child) {
                            if seen.insert(model.model.clone()) {
                                models.push(model);
                            }
                        } else if key != "data" && key != "models" {
                            let model = RelayCatalogModel {
                                model: key.clone(),
                                display_name: None,
                                context_window: None,
                            };
                            if seen.insert(model.model.clone()) {
                                models.push(model);
                            }
                        } else {
                            collect_models_from_value(child, seen, models);
                        }
                    }
                    Value::String(_) if key != "data" && key != "models" => {
                        if let Some(model) = parse_model_entry(child) {
                            if seen.insert(model.model.clone()) {
                                models.push(model);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn parse_model_entry(value: &Value) -> Option<RelayCatalogModel> {
    match value {
        Value::String(model) => {
            let model = model.trim();
            (!model.is_empty()).then(|| RelayCatalogModel {
                model: model.to_string(),
                display_name: None,
                context_window: None,
            })
        }
        Value::Object(_) => {
            let model = extract_first_string(
                value,
                &[
                    &["id"],
                    &["model"],
                    &["name"],
                    &["model_name"],
                    &["modelName"],
                ],
            )?;
            let display_name =
                extract_first_string(value, &[&["display_name"], &["displayName"], &["label"]]);
            let context_window = extract_number(
                value,
                &[
                    &["context_window"],
                    &["contextWindow"],
                    &["context_length"],
                    &["contextLength"],
                    &["max_context_tokens"],
                ],
            )
            .map(|n| n as u64);
            Some(RelayCatalogModel {
                model,
                display_name,
                context_window,
            })
        }
        _ => None,
    }
}

fn truncate(text: &str) -> String {
    const MAX_CHARS: usize = 300;
    if text.chars().count() <= MAX_CHARS {
        return text.to_string();
    }
    let mut out: String = text.chars().take(MAX_CHARS).collect();
    out.push_str("...");
    out
}
