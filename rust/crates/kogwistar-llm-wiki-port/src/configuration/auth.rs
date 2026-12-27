//! Bearer token authentication and JWT integration for LLM Wiki.

use crate::configuration::identity::{IdentityError, LlmWikiIdentity};
use jsonwebtoken::{decode, decode_header, jwk::Jwk, Algorithm, DecodingKey, Validation};
use serde_json::Value;
use std::collections::BTreeSet;
use std::env;
use std::sync::OnceLock;

#[derive(Debug, Clone)]
struct JwksCache {
    keys: Vec<Jwk>,
    fetched_at: std::time::Instant,
}

static JWKS_CACHE: OnceLock<std::sync::Mutex<Option<JwksCache>>> = OnceLock::new();

fn jwks_cache() -> &'static std::sync::Mutex<Option<JwksCache>> {
    JWKS_CACHE.get_or_init(|| std::sync::Mutex::new(None))
}

fn truthy(value: &str) -> bool {
    matches!(
        value.trim().to_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

#[must_use]
pub fn auth_mode() -> String {
    let configured = env::var("LLM_WIKI_AUTH_MODE")
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    if !configured.is_empty()
        && !matches!(
            configured.as_str(),
            "disabled" | "static_token" | "kogwistar_jwt"
        )
    {
        panic!("LLM_WIKI_AUTH_MODE must be disabled, static_token, or kogwistar_jwt");
    }
    if matches!(
        configured.as_str(),
        "disabled" | "static_token" | "kogwistar_jwt"
    ) {
        return configured;
    }
    if env::var("LLM_WIKI_API_TOKEN")
        .unwrap_or_default()
        .trim()
        .is_empty()
        && env::var("LLM_WIKI_MCP_TOKEN")
            .unwrap_or_default()
            .trim()
            .is_empty()
        && !truthy(&env::var("LLM_WIKI_AUTH_REQUIRED").unwrap_or_default())
        && !truthy(&env::var("LLM_WIKI_MCP_AUTH_REQUIRED").unwrap_or_default())
    {
        "disabled".to_string()
    } else {
        "static_token".to_string()
    }
}

fn string_items(value: &Value, split_words: bool) -> BTreeSet<String> {
    match value {
        Value::String(text) => {
            let parts: Vec<&str> = if split_words {
                text.split_whitespace().collect()
            } else {
                text.split(',').collect()
            };
            parts
                .into_iter()
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_lowercase)
                .collect()
        }
        Value::Array(values) => values
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_lowercase)
            .collect(),
        _ => BTreeSet::new(),
    }
}

fn workspace_items(value: &Value) -> BTreeSet<String> {
    match value {
        Value::String(text) => text
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect(),
        Value::Array(values) => values
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => BTreeSet::new(),
    }
}

fn claim_scopes(claims: &Value) -> BTreeSet<String> {
    let mut scopes = string_items(&claims.get("scope").cloned().unwrap_or(Value::Null), true);
    scopes.extend(string_items(
        &claims.get("scp").cloned().unwrap_or(Value::Null),
        true,
    ));
    scopes
}

#[allow(dead_code)]
pub fn configured_workspace_acl() -> Result<Value, IdentityError> {
    let raw = env::var("LLM_WIKI_WORKSPACE_ACL_JSON").unwrap_or_default();
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(Value::Null);
    }
    let value: Value = serde_json::from_str(raw).map_err(|_| IdentityError {
        message: "LLM_WIKI_WORKSPACE_ACL_JSON is not valid JSON".to_string(),
        status: 500,
    })?;
    if !value.is_object() {
        return Err(IdentityError {
            message: "LLM_WIKI_WORKSPACE_ACL_JSON must be an object".to_string(),
            status: 500,
        });
    }
    Ok(value)
}

#[allow(dead_code)]
fn workspace_permissions_inner(
    identity: &LlmWikiIdentity,
    workspace_id: &str,
    acl: &Value,
) -> Result<BTreeSet<String>, IdentityError> {
    let workspace = workspace_id.trim();
    if workspace.is_empty() {
        return Err(IdentityError {
            message: "workspace_id is required for this operation".to_string(),
            status: 400,
        });
    }
    let entry = acl
        .get(&identity.principal_id)
        .or_else(|| acl.get("*"))
        .map(|value| {
            value
                .get("workspaces")
                .filter(|item| item.is_object())
                .unwrap_or(value)
        });
    if let Some(entry) = entry.filter(|item| item.is_object()) {
        return Ok(string_items(
            entry
                .get(workspace)
                .unwrap_or(entry.get("*").unwrap_or(&Value::Null)),
            false,
        ));
    }
    if identity.workspaces.contains(workspace) || identity.workspaces.contains("*") {
        return Ok(identity.scopes.clone());
    }
    Ok(BTreeSet::new())
}

pub async fn authenticate_bearer(
    value: Option<&str>,
) -> Result<Option<LlmWikiIdentity>, IdentityError> {
    let mode = auth_mode();
    if mode == "disabled" {
        return Ok(None);
    }
    let supplied = value.unwrap_or("").trim();
    let supplied = supplied
        .strip_prefix("bearer ")
        .or_else(|| supplied.strip_prefix("Bearer "))
        .unwrap_or(supplied)
        .trim();
    if supplied.is_empty() {
        return Err(IdentityError {
            message: "bearer token is required".to_string(),
            status: 401,
        });
    }
    if mode == "static_token" {
        let api_expected = env::var("LLM_WIKI_API_TOKEN").unwrap_or_default();
        let mcp_expected = env::var("LLM_WIKI_MCP_TOKEN").unwrap_or_default();
        let matched_mcp =
            !mcp_expected.trim().is_empty() && const_time_compare(supplied, mcp_expected.trim());
        let matched_api =
            !api_expected.trim().is_empty() && const_time_compare(supplied, api_expected.trim());
        if !matched_mcp && !matched_api {
            return Err(IdentityError {
                message: "invalid bearer token".to_string(),
                status: 401,
            });
        }
        let principal = if matched_mcp {
            "mcp-client"
        } else {
            "api-client"
        };
        let scopes: BTreeSet<String> = if matched_mcp {
            ["read", "write"].into_iter().map(str::to_owned).collect()
        } else {
            ["read"].into_iter().map(str::to_owned).collect()
        };
        let role = if matched_mcp { "rw" } else { "ro" };
        return Ok(Some(LlmWikiIdentity::new(
            principal,
            scopes,
            role,
            principal,
            &[],
            Value::Null,
            "static_token",
        )));
    }
    if mode == "kogwistar_jwt" {
        return authenticate_jwt(supplied).await;
    }
    Ok(None)
}

fn const_time_compare(a: &str, b: &str) -> bool {
    use subtle::ConstantTimeEq;
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

async fn authenticate_jwt(token: &str) -> Result<Option<LlmWikiIdentity>, IdentityError> {
    let header = decode_header(token).map_err(|_| IdentityError {
        message: "invalid JWT header".to_string(),
        status: 401,
    })?;
    let kid = header.kid.ok_or_else(|| IdentityError {
        message: "JWT missing kid".to_string(),
        status: 401,
    })?;
    let jwks = fetch_jwks().await.map_err(|_| IdentityError {
        message: "failed to fetch JWKS".to_string(),
        status: 500,
    })?;
    let key = jwks
        .keys
        .iter()
        .find(|k| k.common.key_id.as_deref() == Some(&kid))
        .ok_or_else(|| IdentityError {
            message: "JWKS key not found".to_string(),
            status: 401,
        })?;
    let decoding_key = DecodingKey::from_jwk(key).map_err(|_| IdentityError {
        message: "invalid JWK".to_string(),
        status: 500,
    })?;
    let mut validation = Validation::new(Algorithm::RS256);
    validation.validate_exp = true;
    validation.validate_nbf = true;
    validation.required_spec_claims = std::collections::HashSet::new();
    let token_data =
        decode::<Value>(token, &decoding_key, &validation).map_err(|_| IdentityError {
            message: "JWT validation failed".to_string(),
            status: 401,
        })?;
    let claims = token_data.claims;
    let principal = claims
        .get("sub")
        .or_else(|| claims.get("client_id"))
        .or_else(|| claims.get("agent_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| IdentityError {
            message: "JWT missing principal".to_string(),
            status: 401,
        })?
        .to_string();
    let scopes = claim_scopes(&claims);
    let role = claims
        .get("role")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_lowercase)
        .filter(|r| matches!(r.as_str(), "ro" | "rw" | "admin" | "end_user" | "curator"))
        .unwrap_or_else(|| "ro".to_string());
    let workspaces = workspace_items(
        &claims
            .get("workspaces")
            .or_else(|| claims.get("workspace_ids"))
            .or_else(|| claims.get("allowed_workspaces"))
            .cloned()
            .unwrap_or(Value::Null),
    );
    let security_scope = claims
        .get("security_scope")
        .or_else(|| claims.get("tenant"))
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_lowercase)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| principal.clone());
    let groups = string_items(claims.get("groups").unwrap_or(&Value::Null), false);
    let storage_ns = claims
        .get("storage_ns")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    Ok(Some(
        LlmWikiIdentity::new(
            &principal,
            scopes,
            &role,
            &security_scope,
            &workspaces.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
            claims,
            "kogwistar_jwt",
        )
        .with_personal_context(groups, &storage_ns),
    ))
}

async fn fetch_jwks() -> Result<JwksCache, Box<dyn std::error::Error + Send + Sync>> {
    let jwks_url = env::var("KOGWISTAR_JWKS_URL")?;
    {
        let cache = jwks_cache().lock().unwrap();
        if let Some(cached) = cache.as_ref() {
            if cached.fetched_at.elapsed().as_secs() < 300 {
                return Ok(cached.clone());
            }
        }
    }
    // The cache lock is released before the network call, so a slow collector
    // never blocks the other readers of the cache.
    use crate::http_client::HttpTransport;
    let transport = crate::http_client::ReqwestHttpTransport::new()?;
    let response = transport
        .send_json(
            "GET",
            &jwks_url,
            None,
            None,
            std::time::Duration::from_secs(30),
        )
        .await?;
    let response = response.body;
    let keys: Vec<Jwk> = response
        .get("keys")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| serde_json::from_value(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default();
    let fresh = JwksCache {
        keys,
        fetched_at: std::time::Instant::now(),
    };
    let mut cache = jwks_cache().lock().unwrap();
    *cache = Some(fresh.clone());
    Ok(fresh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use serial_test::serial;
    use std::env;

    fn set_env(key: &str, val: &str) {
        unsafe { env::set_var(key, val) }
    }

    fn clear_env() {
        unsafe {
            env::remove_var("LLM_WIKI_AUTH_MODE");
            env::remove_var("LLM_WIKI_API_TOKEN");
            env::remove_var("LLM_WIKI_MCP_TOKEN");
            env::remove_var("LLM_WIKI_AUTH_REQUIRED");
            env::remove_var("LLM_WIKI_MCP_AUTH_REQUIRED");
            env::remove_var("LLM_WIKI_WORKSPACE_ACL_JSON");
        }
    }

    #[test]
    #[serial]
    fn auth_mode_disabled_explicit() {
        clear_env();
        set_env("LLM_WIKI_AUTH_MODE", "disabled");
        assert_eq!(auth_mode(), "disabled");
        clear_env();
    }

    #[test]
    #[serial]
    fn auth_mode_static_token_explicit() {
        clear_env();
        set_env("LLM_WIKI_AUTH_MODE", "static_token");
        assert_eq!(auth_mode(), "static_token");
        clear_env();
    }

    #[test]
    #[serial]
    fn auth_mode_kogwistar_jwt_explicit() {
        clear_env();
        set_env("LLM_WIKI_AUTH_MODE", "kogwistar_jwt");
        assert_eq!(auth_mode(), "kogwistar_jwt");
        clear_env();
    }

    #[test]
    #[serial]
    fn auth_mode_invalid_panics() {
        clear_env();
        set_env("LLM_WIKI_AUTH_MODE", "invalid");
        let result = std::panic::catch_unwind(auth_mode);
        assert!(result.is_err());
        clear_env();
    }

    #[test]
    #[serial]
    fn auth_mode_defaults_to_static_when_token_set() {
        clear_env();
        set_env("LLM_WIKI_API_TOKEN", "secret");
        assert_eq!(auth_mode(), "static_token");
        clear_env();
    }

    #[test]
    #[serial]
    fn auth_mode_defaults_to_disabled_when_no_token() {
        clear_env();
        assert_eq!(auth_mode(), "disabled");
        clear_env();
    }

    #[tokio::test]
    #[serial]
    async fn authenticate_bearer_disabled_returns_none() {
        clear_env();
        set_env("LLM_WIKI_AUTH_MODE", "disabled");
        let result = authenticate_bearer(Some("bearer anything")).await.unwrap();
        assert!(result.is_none());
        clear_env();
    }

    #[tokio::test]
    #[serial]
    async fn authenticate_bearer_missing_token_errors() {
        clear_env();
        set_env("LLM_WIKI_AUTH_MODE", "static_token");
        set_env("LLM_WIKI_API_TOKEN", "secret");
        let err = authenticate_bearer(None).await.unwrap_err();
        assert_eq!(err.status, 401);
        assert!(err.message.contains("required"));
        clear_env();
    }

    #[tokio::test]
    #[serial]
    async fn authenticate_bearer_empty_token_errors() {
        clear_env();
        set_env("LLM_WIKI_AUTH_MODE", "static_token");
        set_env("LLM_WIKI_API_TOKEN", "secret");
        let err = authenticate_bearer(Some("bearer ")).await.unwrap_err();
        assert_eq!(err.status, 401);
        clear_env();
    }

    #[tokio::test]
    #[serial]
    async fn authenticate_bearer_static_token_match() {
        clear_env();
        set_env("LLM_WIKI_AUTH_MODE", "static_token");
        set_env("LLM_WIKI_API_TOKEN", "secret123");
        let identity = authenticate_bearer(Some("bearer secret123"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(identity.principal_id, "api-client");
        assert_eq!(identity.role, "ro");
        assert!(identity.scopes.contains("read"));
        assert!(!identity.scopes.contains("write"));
        clear_env();
    }

    #[tokio::test]
    #[serial]
    async fn authenticate_bearer_static_token_mcp_match() {
        clear_env();
        set_env("LLM_WIKI_AUTH_MODE", "static_token");
        set_env("LLM_WIKI_MCP_TOKEN", "mcp-secret");
        let identity = authenticate_bearer(Some("bearer mcp-secret"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(identity.principal_id, "mcp-client");
        assert_eq!(identity.role, "rw");
        assert!(identity.scopes.contains("read"));
        assert!(identity.scopes.contains("write"));
        clear_env();
    }

    #[tokio::test]
    #[serial]
    async fn authenticate_bearer_static_token_invalid() {
        clear_env();
        set_env("LLM_WIKI_AUTH_MODE", "static_token");
        set_env("LLM_WIKI_API_TOKEN", "secret123");
        let err = authenticate_bearer(Some("bearer wrong")).await.unwrap_err();
        assert_eq!(err.status, 401);
        assert!(err.message.contains("invalid"));
        clear_env();
    }

    #[test]
    #[serial]
    fn claim_scopes_parses_space_and_comma() {
        let claims = json!({"scope": "read write", "scp": "admin"});
        let scopes = claim_scopes(&claims);
        assert!(scopes.contains("read"));
        assert!(scopes.contains("write"));
        assert!(scopes.contains("admin"));
    }

    #[test]
    #[serial]
    fn workspace_items_preserves_case() {
        let value = json!(["Team-A", "team-b"]);
        let items = workspace_items(&value);
        assert!(items.contains("Team-A"));
        assert!(items.contains("team-b"));
    }
}
