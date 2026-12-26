use crate::{
    auth::AuthUser,
    db,
    error::ApiError,
    state::{AppState, Change},
};
use account_desk_protocol::{
    now_seconds, validate_identity_key, validate_key_version, validate_label, validate_observation,
    validate_plan, validate_remote_id, validate_user_name, AccountView, CreateAccountRequest,
    EventView, HealthView, ObservationBatch, SecretEnvelope, TeamInfo, UpdateAccountRequest,
    UpdateProfileRequest, MAX_OBSERVATIONS, PROTOCOL_VERSION,
};
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::sse::{Event, KeepAlive, Sse},
    routing::{get, patch, post},
    Json, Router,
};
use futures_util::{stream, Stream, StreamExt};
use serde::Deserialize;
use serde_json::json;
use std::{convert::Infallible, time::Duration};
use tower_http::{limit::RequestBodyLimitLayer, trace::TraceLayer};

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(health))
        .route("/readyz", get(ready))
        .route("/v1/team", get(team))
        .route("/v1/grades", post(crate::grades::act))
        .route("/v1/workspace", post(crate::workspace::act))
        .merge(crate::invites::routes())
        .route("/v1/me", patch(update_profile))
        .route("/v1/me/usage", axum::routing::put(update_usage))
        .route("/v1/accounts/secrets", post(account_secrets))
        .route("/v1/accounts", get(list_accounts).post(create_account))
        .route(
            "/v1/accounts/{id}",
            patch(update_account).delete(delete_account),
        )
        .route("/v1/events", get(list_events))
        .route("/v1/stream", get(stream_events))
        .layer(RequestBodyLimitLayer::new(256 * 1024))
        .route(
            "/v1/observations",
            post(post_observations).layer(RequestBodyLimitLayer::new(1024 * 1024)),
        )
        .route(
            "/v1/device-books",
            post(crate::device_books::handle)
                .layer::<_, Infallible>(axum::middleware::from_fn_with_state(
                    state.clone(),
                    crate::device_books::turns::admit,
                ))
                .layer(axum::extract::DefaultBodyLimit::max(5 * 1024 * 1024)),
        )
        .layer(axum::middleware::from_fn(observe_response))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn observe_response(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let route = request
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .cloned();
    let started = std::time::Instant::now();
    let response = next.run(request).await;
    let duration_ms = started.elapsed().as_millis() as u64;
    let status = response.status();
    if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS || duration_ms >= 2000 {
        let endpoint = route.as_ref().map_or("unknown", |path| path.as_str());
        tracing::warn!(
            endpoint,
            duration_ms,
            status = status.as_u16(),
            "team request needs attention"
        );
    }
    response
}

async fn health() -> Json<HealthView> {
    Json(HealthView {
        status: "ok".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        protocol_version: PROTOCOL_VERSION,
        database_version: None,
    })
}

async fn ready(State(state): State<AppState>) -> Result<Json<HealthView>, ApiError> {
    let database_version = db::schema_version(&state.pool).await?;
    Ok(Json(HealthView {
        status: "ok".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        protocol_version: PROTOCOL_VERSION,
        database_version: Some(database_version),
    }))
}

fn needs_legacy_ids(headers: &HeaderMap) -> bool {
    headers.get("user-agent").and_then(|ua| ua.to_str().ok()) == Some("AccountDesk/2.0.0")
        && !headers.contains_key("x-account-desk-aliases")
}

async fn member_info(
    state: &AppState,
    user: &AuthUser,
    headers: &HeaderMap,
) -> Result<Json<TeamInfo>, ApiError> {
    let mut info = db::team_info(&state.pool, &user.team_id, &user.id)
        .await?
        .ok_or_else(|| ApiError::not_found("团队不存在。"))?;
    if let Some(snapshot) = crate::grades::snapshot(&state.pool, user).await? {
        info.usage.clear();
        info.role = match snapshot["me"]["grade"].as_i64() {
            Some(8) => "owner",
            Some(7) => "admin",
            _ => "member",
        }
        .into();
        info.capabilities = vec![
            "gradesV1".into(),
            "teamStreamV1".into(),
            "teamInvitesV1".into(),
        ];
        info.workspace = snapshot;
        return Ok(Json(info));
    }
    info.workspace = crate::workspace::snapshot(&state.pool, user).await?;
    info.workspace["gradesAvailable"] = json!(true);
    info.usage
        .retain(|mark| info.workspace["directory"].get(&mark.account_id).is_some());
    if needs_legacy_ids(headers) && !info.usage.is_empty() {
        let aliases = db::legacy_status_ids(&state.pool, &user.team_id, &user.id).await?;
        for mark in &mut info.usage {
            if let Some((id, _, _)) = aliases.get(&mark.account_id) {
                mark.account_id.clone_from(id);
            }
        }
    }
    Ok(Json(info))
}

async fn update_profile(
    headers: HeaderMap,
    user: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<UpdateProfileRequest>,
) -> Result<Json<TeamInfo>, ApiError> {
    let name = validate_user_name(&request.name).map_err(ApiError::bad_request)?;
    db::update_user_name(&state.pool, &user.id, &name).await?;
    state.publish(&user.team_id, Change::Profile);
    member_info(&state, &user, &headers).await
}

async fn team(
    user: AuthUser,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<TeamInfo>, ApiError> {
    member_info(&state, &user, &headers).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UsageInput {
    account_id: String,
}

async fn update_usage(
    user: AuthUser,
    State(state): State<AppState>,
    Json(input): Json<UsageInput>,
) -> Result<StatusCode, ApiError> {
    // An excluded or private selection clears the previous marker without naming the new account.
    let account = (!input.account_id.is_empty()).then_some(input.account_id.as_str());
    if let Some(id) = account {
        validate_remote_id(id).map_err(ApiError::bad_request)?;
    }
    db::mark_usage(&state.pool, &user, account).await?;
    state.publish(&user.team_id, Change::Usage);
    Ok(StatusCode::NO_CONTENT)
}

fn allow_credential_client(headers: &HeaderMap) -> Result<(), ApiError> {
    // The old desktop client persists everything it receives. The database
    // access policy applies independently of this compatibility safeguard.
    if headers
        .get("user-agent")
        .is_some_and(|v| v.as_bytes().starts_with(b"AccountDesk/"))
        && !headers.contains_key("x-account-desk-workspace")
    {
        return Err(ApiError::bad_request("请升级客户端后按需访问团队凭据。"));
    }
    Ok(())
}

async fn account_secrets(
    user: AuthUser,
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(ids): Json<Vec<String>>,
) -> Result<Json<Vec<AccountView>>, ApiError> {
    user.require_member()?;
    allow_credential_client(&headers)?;
    if ids.is_empty() || ids.len() > 100 {
        return Err(ApiError::bad_request("请指定 1 至 100 个账号。"));
    }
    for id in &ids {
        validate_remote_id(id).map_err(ApiError::bad_request)?;
    }
    let mut rows = db::selected_accounts(&state.pool, &user.team_id, &user.id, &ids).await?;
    crate::workspace::filter_accounts(&state.pool, &user, &mut rows).await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
struct AccountsQuery {
    include: Option<String>,
}

async fn list_accounts(
    user: AuthUser,
    State(state): State<AppState>,
    Query(query): Query<AccountsQuery>,
    headers: HeaderMap,
) -> Result<Json<Vec<AccountView>>, ApiError> {
    let include_secret = query.include.as_deref() == Some("secret");
    if include_secret {
        user.require_member()?;
        allow_credential_client(&headers)?;
    }
    let mut accounts =
        db::list_accounts(&state.pool, &user.team_id, include_secret, Some(&user.id)).await?;
    crate::workspace::filter_accounts(&state.pool, &user, &mut accounts).await?;
    if !include_secret && needs_legacy_ids(&headers) {
        let aliases = db::legacy_status_ids(&state.pool, &user.team_id, &user.id).await?;
        for row in &mut accounts {
            if let Some((id, label, plan)) = aliases.get(&row.remote_id) {
                // Old versions only know this member's status-only record.
                // Never serve a credential under a different AEAD resource ID.
                row.remote_id.clone_from(id);
                row.label.clone_from(label);
                row.plan.clone_from(plan);
                row.previous_ids.clear();
                row.can_delete = false;
                row.identity_key = None;
                row.has_secret = false;
                row.revision = 0;
                row.key_version = None;
            }
        }
    }
    Ok(Json(accounts))
}

async fn create_account(
    user: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<CreateAccountRequest>,
) -> Result<(StatusCode, Json<AccountView>), ApiError> {
    user.require_member()?;
    validate_remote_id(&request.remote_id).map_err(ApiError::bad_request)?;
    if let Some(identity) = &request.identity_key {
        validate_identity_key(identity).map_err(ApiError::bad_request)?;
    }
    if let Some(version) = request.key_version {
        validate_key_version(version).map_err(ApiError::bad_request)?;
    }
    match (&request.secret, request.key_version) {
        (Some(secret), Some(_)) => validate_secret(secret)?,
        (Some(_), None) => return Err(ApiError::bad_request("加密凭据缺少 keyVersion。")),
        (None, Some(_)) => {
            return Err(ApiError::bad_request("keyVersion 只能随加密凭据一起提交。"))
        }
        (None, None) => {}
    }
    let request = CreateAccountRequest {
        remote_id: request.remote_id,
        label: validate_label(&request.label).map_err(ApiError::bad_request)?,
        plan: validate_plan(&request.plan).map_err(ApiError::bad_request)?,
        identity_key: request.identity_key,
        key_version: request.key_version,
        secret: request.secret,
    };
    let (view, _) = db::create_account(&state.pool, &user, &request, now_seconds()).await?;
    state.publish(&user.team_id, Change::Events);
    state.publish(&user.team_id, Change::Profile);
    Ok((StatusCode::CREATED, Json(view)))
}

async fn update_account(
    user: AuthUser,
    State(state): State<AppState>,
    Path(remote_id): Path<String>,
    Json(request): Json<UpdateAccountRequest>,
) -> Result<Json<AccountView>, ApiError> {
    user.require_member()?;
    validate_remote_id(&remote_id).map_err(ApiError::bad_request)?;
    if request.label.is_none()
        && request.plan.is_none()
        && request.identity_key.is_none()
        && request.key_version.is_none()
        && request.secret.is_none()
    {
        return Err(ApiError::bad_request("至少提供一个要更新的字段。"));
    }
    if let Some(label) = &request.label {
        validate_label(label).map_err(ApiError::bad_request)?;
    }
    if let Some(plan) = &request.plan {
        validate_plan(plan).map_err(ApiError::bad_request)?;
    }
    if let Some(identity) = &request.identity_key {
        validate_identity_key(identity).map_err(ApiError::bad_request)?;
    }
    if let Some(version) = request.key_version {
        validate_key_version(version).map_err(ApiError::bad_request)?;
    }
    if let Some(secret) = &request.secret {
        validate_secret(secret)?;
        if request.key_version.is_none() {
            return Err(ApiError::bad_request("加密凭据缺少 keyVersion。"));
        }
        if request.base_revision.is_none() {
            return Err(ApiError::bad_request("更新加密凭据需要 baseRevision。"));
        }
    } else if request.key_version.is_some() {
        return Err(ApiError::bad_request(
            "keyVersion 变更必须同时提供新的加密凭据。",
        ));
    }
    let (view, _) =
        db::update_account(&state.pool, &user, &remote_id, &request, now_seconds()).await?;
    state.publish(&user.team_id, Change::Events);
    state.publish(&user.team_id, Change::Profile);
    Ok(Json(view))
}

async fn delete_account(
    user: AuthUser,
    State(state): State<AppState>,
    Path(remote_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    user.require_member()?;
    validate_remote_id(&remote_id).map_err(ApiError::bad_request)?;
    db::delete_account(
        &state.pool,
        &user.team_id,
        Some(&user),
        &remote_id,
        now_seconds(),
    )
    .await?;
    state.publish(&user.team_id, Change::Events);
    state.publish(&user.team_id, Change::Profile);
    Ok(StatusCode::NO_CONTENT)
}

async fn post_observations(
    user: AuthUser,
    State(state): State<AppState>,
    Json(mut batch): Json<ObservationBatch>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if user.role == "viewer" {
        return Err(ApiError::forbidden());
    }
    if batch.observations.is_empty() {
        return Ok(Json(json!({ "accepted": 0 })));
    }
    if batch.observations.len() > MAX_OBSERVATIONS {
        return Err(ApiError::bad_request("单次观测数量过多。"));
    }
    let now = now_seconds();
    for observation in &mut batch.observations {
        // Safely adapt mild client forward clock skew (up to 24h) and benign API boundary quirks.
        if observation.observed_at > now && observation.observed_at <= now + 86_400 {
            observation.observed_at = now;
        }
        if let Some(quota) = observation.quota.as_mut() {
            if quota.next_card_expiry == Some(0) {
                quota.next_card_expiry = None;
            }
            for window in &mut quota.windows {
                if window.used_percent.is_finite() {
                    if window.used_percent > 100.0 && window.used_percent <= 200.0 {
                        window.used_percent = 100.0;
                    } else if window.used_percent < 0.0 && window.used_percent >= -1.0 {
                        window.used_percent = 0.0;
                    }
                }
                if window.duration_minutes == Some(0) {
                    window.duration_minutes = None;
                }
                if window.resets_at == Some(0) {
                    window.resets_at = None;
                }
            }
        }
        validate_observation(observation, now).map_err(ApiError::bad_request)?;
    }
    let events = db::insert_observations(&state.pool, &user, &batch.observations, now).await?;
    if !events.is_empty() {
        state.publish(&user.team_id, Change::Events);
    }
    Ok(Json(json!({ "accepted": events.len() })))
}

#[derive(Deserialize)]
struct EventsQuery {
    since: Option<i64>,
    limit: Option<i64>,
}

async fn list_events(
    user: AuthUser,
    State(state): State<AppState>,
    Query(query): Query<EventsQuery>,
) -> Result<Json<Vec<EventView>>, ApiError> {
    let since = query.since.unwrap_or(0).max(0);
    let limit = query.limit.unwrap_or(200).clamp(1, 500);
    let mut events = db::list_events(&state.pool, &user.team_id, since, limit).await?;
    crate::workspace::redact(&state.pool, &user, &mut events).await?;
    Ok(Json(events))
}

#[derive(Deserialize)]
struct StreamQuery {
    since: Option<i64>,
}

async fn stream_events(
    user: AuthUser,
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<StreamQuery>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let header_since = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<i64>().ok());
    let since = header_since.or(query.since).unwrap_or(0).max(0);
    // Broadcasts wake the reader; only the durable, ordered log advances its cursor.
    let receiver = state.events.subscribe();
    let pages = stream::unfold(
        (state, user, receiver, since, false),
        |(state, user, mut receiver, mut after, wait)| async move {
            let change = if wait {
                tokio::time::timeout(Duration::from_secs(5), async {
                    loop {
                        match receiver.recv().await {
                            Ok((team, change)) if team == user.team_id => return change,
                            Ok(_) => continue,
                            // A slow reader may have missed a transient notification.
                            Err(_) => return Change::Profile,
                        }
                    }
                })
                .await
                .unwrap_or(Change::Events)
            } else {
                Change::Events
            };
            let floor: i64 = sqlx::query_scalar(
                "SELECT t.event_floor FROM devices d JOIN users u ON u.id=d.user_id
            JOIN teams t ON t.id=u.team_id WHERE d.id=?1 AND u.id=?2 AND t.id=?3
            AND u.disabled=0 AND d.revoked_at IS NULL",
            )
            .bind(&user.device_id)
            .bind(&user.id)
            .bind(&user.team_id)
            .fetch_optional(&state.pool)
            .await
            .ok()??;
            let mut page = Vec::new();
            // Marker and name changes are snapshot hints only, never durable
            // login history. They have no ID and cannot advance Last-Event-ID.
            if change != Change::Events {
                let kind = if change == Change::Usage {
                    "usage.changed"
                } else {
                    "team.changed"
                };
                page.push(Ok(Event::default().event(kind).data("{}")));
            }
            if crate::grades::enabled(&state.pool, &user.team_id)
                .await
                .ok()?
            {
                return Some((stream::iter(page), (state, user, receiver, after, true)));
            }
            if after < floor {
                after = floor;
                page.push(Ok(Event::default()
                    .event("snapshot.required")
                    .id(floor.to_string())
                    .data("{}")));
            }
            let mut rows = db::list_events(&state.pool, &user.team_id, after, 200)
                .await
                .ok()?;
            crate::workspace::redact(&state.pool, &user, &mut rows)
                .await
                .ok()?;
            let wait = rows.len() < 200;
            for row in rows {
                after = row.id;
                page.push(to_sse(row));
            }
            Some((stream::iter(page), (state, user, receiver, after, wait)))
        },
    );
    Ok(Sse::new(pages.flatten()).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

fn to_sse(event: EventView) -> Result<Event, Infallible> {
    Ok(Event::default()
        .id(event.id.to_string())
        .event(event.kind)
        .data(event.payload.to_string()))
}

fn validate_secret(secret: &SecretEnvelope) -> Result<(), ApiError> {
    use base64::Engine;
    let nonce = base64::engine::general_purpose::STANDARD
        .decode(secret.nonce.as_bytes())
        .map_err(|_| ApiError::bad_request("加密凭据 nonce 不是有效 base64。"))?;
    if nonce.len() != 12 {
        return Err(ApiError::bad_request("加密凭据 nonce 必须为 12 字节。"));
    }
    let ciphertext = base64::engine::general_purpose::STANDARD
        .decode(secret.ciphertext.as_bytes())
        .map_err(|_| ApiError::bad_request("加密凭据不是有效 base64。"))?;
    if ciphertext.is_empty() || ciphertext.len() > 32 * 1024 {
        return Err(ApiError::bad_request("加密凭据大小超出范围。"));
    }
    Ok(())
}
