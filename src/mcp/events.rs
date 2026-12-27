//! Optional MCP adapter. Neither subscriptions nor webhook acknowledgments
//! carry execution authority. Only the registry supplies terminal status.
mod delivery;
mod webhook;
use super::{
    response::{rpc_error, rpc_error_with_data, rpc_result},
    AuthContext, ToolRuntime,
};
use crate::{auth, Database};
use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::{DateTime, Utc};
pub(crate) use delivery::start;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;
use uuid::Uuid;
use webcodex_store::mcp_events::{Delivery, Subscription};

pub(super) const METHODS: [&str; 3] = ["events/list", "events/subscribe", "events/unsubscribe"];
const NAME: &str = "job.terminal";
fn now() -> i64 {
    Utc::now().timestamp_micros()
}
fn timestamp(us: i64) -> String {
    DateTime::from_timestamp_micros(us)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}
fn digest(v: Value) -> String {
    format!("{:x}", Sha256::digest(v.to_string()))
}

pub(super) fn eligible(a: &AuthContext) -> bool {
    (a.personal_user_id().is_some()
        || (a.is_oauth_token()
            && a.token_kind.as_deref() == Some("oauth2")
            && a.user_id.is_some()
            && a.allowed_client_id.is_some()))
        && a.api_key_id.is_some()
        && a.has_scope(auth::SCOPE_RUNTIME_READ)
        && a.has_scope(auth::SCOPE_PROJECT_READ)
        && auth::oauth_mcp_security_scheme_scopes("observe_jobs").is_some_and(|plans| {
            plans
                .iter()
                .any(|p| p.iter().all(|scope| a.has_scope(scope)))
        })
}

// Pin the exact grant. A new login for the same user never revives a revoked
// subscription. An authenticated refresh may replace the access token.
fn authority(
    db: &Database,
    s: &Subscription,
    worker: Option<&crate::config::OAuth2Config>,
) -> Option<(AuthContext, i64)> {
    let user = db.get_user_by_id(&s.user_id).ok()??;
    if user.is_disabled() {
        return None;
    }
    let (kind, token_kind, scopes, expires) = if let Some(client) = &s.client {
        let token = db.get_oauth_access_token_by_id(&s.credential).ok()??;
        let owner = db.get_oauth_client_by_client_id(client).ok()??;
        if !owner.is_managed_user_owned()
            || token.subject_kind != "managed_user"
            || token.subject_id != user.id
            || token.user_id.as_ref() != Some(&user.id)
            || token.client_id != *client
            || token.shared_key_hash.is_some()
            || token
                .scopes
                .split_whitespace()
                .any(|scope| scope == auth::SCOPE_ADMIN)
            || (owner.dynamic_registration.is_some() && owner.owner_user_id != token.user_id)
        {
            return None;
        }
        let ingress = match db.oauth_client_public_ingress_entry_id(client).ok()? {
            Some(id) => Some(db.get_public_ingress_entry(&id).ok()??),
            None => None,
        };
        // HTTP already checked the deployment configuration. The background sender
        // must check the current registration policy too, including after restart.
        if worker.is_some_and(|cfg| {
            !cfg.enabled || !cfg.accepts_client_registration(&owner, ingress.as_ref())
        }) || !db
            .oauth_access_token_matches_public_ingress(
                &token.token_hash,
                ingress.as_ref().map(|e| e.fence()).as_ref(),
            )
            .ok()?
        {
            return None;
        }
        (
            auth::AuthKind::OAuth2Token,
            "oauth2",
            token.scopes_vec(),
            token.expires_at,
        )
    } else {
        let key = db.get_api_key_by_id(&s.credential).ok()??;
        if key.revoked_at.is_some()
            || key.kind() != crate::models::TOKEN_KIND_USER
            || key.user_id != user.id
        {
            return None;
        }
        (
            auth::AuthKind::ApiToken,
            "user",
            key.scopes_vec(),
            key.expires_at.unwrap_or(i64::MAX),
        )
    };
    let a = AuthContext {
        user_id: Some(user.id),
        username: Some(user.username),
        api_key_id: Some(s.credential.clone()),
        allowed_client_id: s.client.clone(),
        token_kind: Some(token_kind.into()),
        scopes,
        ..AuthContext::new(kind)
    };
    let until = expires.saturating_mul(1_000_000);
    (eligible(&a) && until > now()).then_some((a, until))
}

fn job_pin(client: &str, owner: Option<&str>) -> String {
    digest(json!([client, owner]))
}

async fn scope_pin(rt: &ToolRuntime, a: &AuthContext, s: &Subscription) -> Option<String> {
    if let Some(job) = &s.job {
        let access = crate::runner_http::runner_access_from_auth(Some(a));
        let snapshot = rt
            .runner_registry
            .job_terminal_registration_snapshot_for_auth(access.as_ref(), job)
            .await
            .ok()?;
        return Some(job_pin(
            &snapshot.client_id,
            snapshot.owner_at_admission.as_deref(),
        ));
    }
    let id = s.project.as_deref()?;
    let p = rt
        .resolve_project_metadata_for_auth(id, Some(a))
        .await
        .ok()?;
    if p.resolved_id != id {
        return None;
    }
    p.workflow_project_identity()
}

fn catalog() -> Value {
    json!({"events": [{
        "name": NAME,
        "description": "A public Job reached a terminal state. Specify exactly one job_id or canonical project_id. Read the original result with observe_jobs. No historical replay.",
        "delivery": ["webhook"],
        "inputSchema": {
            "type": "object",
            "properties": {
                "job_id": {"type":"string", "minLength":1, "maxLength":128},
                "project_id": {"type":"string", "minLength":1, "maxLength":512}
            },
            "oneOf": [{"required":["job_id"]}, {"required":["project_id"]}],
            "additionalProperties": false
        },
        "payloadSchema": {
            "type": "object",
            "properties": {
                "job_id": {"type":"string"},
                "project_id": {"type":["string","null"]},
                "terminal_status": {"type":"string"}
            },
            "required": ["job_id","project_id","terminal_status"],
            "additionalProperties": false
        }
    }]})
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    name: String,
    arguments: Filter,
    delivery: Destination,
    #[serde(default, rename = "ttlMs")]
    ttl: Option<u64>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(rename = "_meta")]
    _meta: Option<Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Filter {
    job_id: Option<String>,
    project_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Destination {
    mode: String,
    url: String,
    secret: Option<String>,
}

pub(super) async fn handle(
    rt: &ToolRuntime,
    a: &AuthContext,
    id: Option<Value>,
    method: &str,
    params: Value,
) -> Value {
    process(rt, a, id, method, params, webhook::verify).await
}

async fn process(
    rt: &ToolRuntime,
    a: &AuthContext,
    id: Option<Value>,
    method: &str,
    params: Value,
    verify: impl AsyncFn(&Subscription) -> Result<(), webhook::Failure>,
) -> Value {
    let invalid = || rpc_error(id.clone(), -32602, "Invalid event parameters");
    let denied = || rpc_error(id.clone(), -32001, "Event scope unavailable");
    let callback_error = |reason: &str| {
        rpc_error_with_data(
            id.clone(),
            -32015,
            "CallbackEndpointError",
            json!({"reason":reason}),
        )
    };
    let Some(db) = rt
        .job_terminal_db
        .as_ref()
        .filter(|db| db.events_enabled() && eligible(a))
    else {
        return denied();
    };
    if method == "events/list" {
        return if (params.is_null() || params.is_object()) && params["cursor"].is_null() {
            rpc_result(id, catalog())
        } else {
            invalid()
        };
    }
    if method == "events/unsubscribe"
        && (params.get("ttlMs").is_some() || params.get("cursor").is_some())
    {
        return invalid();
    }
    if !params["arguments"]
        .as_object()
        .is_some_and(|args| args.len() == 1)
    {
        return invalid();
    }
    let Ok(p) = serde_json::from_value::<Params>(params) else {
        return invalid();
    };
    let job = p.arguments.job_id;
    let project = p.arguments.project_id;
    if p.name != NAME
        || p.delivery.mode != "webhook"
        || p.cursor.is_some()
        || job.is_some() == project.is_some()
        || job.as_ref().is_some_and(|v| v.is_empty() || v.len() > 128)
        || project
            .as_ref()
            .is_some_and(|v| v.is_empty() || v.len() > 512)
    {
        return invalid();
    }
    let url = p.delivery.url;
    if webhook::callback(&url).is_err() {
        return callback_error("invalid_url");
    }
    let user_id = a.user_id.clone().unwrap();
    let client = a
        .is_oauth_token()
        .then(|| a.allowed_client_id.clone().unwrap());
    let sub_id = format!(
        "sub_{}",
        digest(json!([user_id, client, NAME, job, project, url]))
    );
    if method == "events/unsubscribe" {
        return if db.unsubscribe_event(&sub_id, &user_id, None).is_ok() {
            rpc_result(id, json!({}))
        } else {
            denied()
        };
    }
    let Some(secret) = p
        .delivery
        .secret
        .as_deref()
        .and_then(|v| v.strip_prefix("whsec_"))
        .filter(|v| v.len() <= 88)
        .and_then(|v| STANDARD.decode(v).ok())
        .filter(|v| (24..=64).contains(&v.len()))
    else {
        return invalid();
    };
    let mut s = Subscription {
        id: sub_id,
        user_id,
        client,
        credential: a.api_key_id.clone().unwrap(),
        job,
        project,
        pin: None,
        url,
        secret,
        verified: 0,
        expires: 0,
        generation: Uuid::new_v4().to_string(),
    };
    let Some((auth, _)) = authority(db, &s, None) else {
        return denied();
    };
    let Some(pin) = scope_pin(rt, &auth, &s).await else {
        return denied();
    };
    s.pin = Some(pin);
    let verified = db
        .event_verified_at(&s.user_id, s.client.as_deref(), &s.url, now())
        .ok()
        .flatten();
    s.verified = if let Some(ts) = verified.filter(|ts| *ts > now() - 300_000_000) {
        ts
    } else {
        if let Err(reason) = tokio::time::timeout(Duration::from_secs(10), verify(&s))
            .await
            .unwrap_or(Err("timeout"))
        {
            return callback_error(reason);
        }
        now()
    };
    let Some((auth, until)) = authority(db, &s, None) else {
        return denied();
    };
    if scope_pin(rt, &auth, &s).await != s.pin {
        return denied();
    }
    let ttl = p.ttl.unwrap_or(86_400_000).clamp(1000, 86_400_000);
    s.expires = (now() + ttl as i64 * 1000).min(until);
    if db.subscribe_event(&s).is_err() {
        return denied();
    }
    rpc_result(
        id,
        json!({"id":s.id,"refreshBefore":timestamp(s.expires),"cursor":null,"truncated":false}),
    )
}

#[cfg(test)]
pub(crate) mod tests;
