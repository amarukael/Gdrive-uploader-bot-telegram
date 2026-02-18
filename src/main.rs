mod config;
mod db;
mod tokens;
mod services;
mod types;

use axum::{
    body,
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::post,
    Router,
};
use config::AppConfig;
use services::{telegram, google_drive};
use sqlx::PgPool;
use tower_http::{
    classify::ServerErrorsFailureClass,
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, RequestId, SetRequestIdLayer},
    trace::TraceLayer,
};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};
use types::*;

#[derive(Clone)]
struct AppState {
    cfg: AppConfig,
    pool: PgPool,
    http: reqwest::Client,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();

    let env_filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info"));
    let file_appender = tracing_appender::rolling::daily("logs", "app.log");
    let (file_writer, _file_guard) = tracing_appender::non_blocking(file_appender);

    tracing_subscriber::registry()
        .with(env_filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stdout)
                .with_target(true)
                .with_level(true),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(file_writer)
                .with_ansi(false)
                .with_target(true)
                .with_level(true),
        )
        .init();

    let cfg = AppConfig::from_env()?;
    let pool = db::new_pool(&cfg.database_url).await?;
    let http = reqwest::Client::new();

    let state = AppState { cfg, pool, http };
    let trace_layer = TraceLayer::new_for_http()
        .make_span_with(|request: &axum::http::Request<axum::body::Body>| {
            let trace_id = request
                .headers()
                .get("x-request-id")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string())
                .or_else(|| {
                    request
                        .extensions()
                        .get::<RequestId>()
                        .and_then(|rid| rid.header_value().to_str().ok().map(|s| s.to_string()))
                })
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

            tracing::info_span!(
                "http_request",
                method = %request.method(),
                uri = %request.uri(),
                trace_id = %trace_id
            )
        })
        .on_request(
            |request: &axum::http::Request<axum::body::Body>, _span: &tracing::Span| {
                tracing::info!(
                    method = %request.method(),
                    uri = %request.uri(),
                    "request started"
                );
            },
        )
        .on_response(
            |response: &axum::http::Response<axum::body::Body>,
             latency: std::time::Duration,
             _span: &tracing::Span| {
                tracing::info!(
                    status = %response.status(),
                    latency_ms = latency.as_millis(),
                    "request finished"
                );
            },
        )
        .on_failure(
            |failure_classification: ServerErrorsFailureClass,
             latency: std::time::Duration,
             _span: &tracing::Span| {
                tracing::error!(
                    failure_classification = ?failure_classification,
                    latency_ms = latency.as_millis(),
                    "request failed"
                );
            },
        );

    let app = Router::new()
        .route("/webhook", post(webhook))
        .with_state(state)
        .layer(trace_layer)
        .layer(PropagateRequestIdLayer::x_request_id())
        .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid));

    let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await?;
    tracing::info!("Listening on :3000");
    axum::serve(listener, app).await?;

    Ok(())
}

#[tracing::instrument(
    skip(st, headers, request),
    fields(trace_id = tracing::field::Empty)
)]
async fn webhook(
    State(st): State<AppState>,
    headers: HeaderMap,
    request: Request,
) -> impl IntoResponse {
    let trace_id = headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    tracing::Span::current().record("trace_id", tracing::field::display(&trace_id));

    let incoming_secret = headers
        .get("X-Telegram-Bot-Api-Secret-Token")
        .and_then(|v| v.to_str().ok());

    if incoming_secret != Some(st.cfg.telegram_webhook_secret.as_str()) {
        tracing::warn!(
            trace_id = %trace_id,
            "Unauthorized webhook request: missing or invalid Telegram secret token header"
        );
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    }
    tracing::debug!(trace_id = %trace_id, "Webhook secret verification passed");

    let body_bytes = match body::to_bytes(request.into_body(), usize::MAX).await {
        Ok(bytes) => bytes,
        Err(e) => {
            tracing::warn!(trace_id = %trace_id, "Failed to read webhook body: {:?}", e);
            return (StatusCode::BAD_REQUEST, "Invalid webhook body").into_response();
        }
    };

    let payload: TelegramWebhook = match serde_json::from_slice(&body_bytes) {
        Ok(payload) => payload,
        Err(e) => {
            tracing::warn!(trace_id = %trace_id, "Failed to parse webhook payload: {:?}", e);
            return (StatusCode::BAD_REQUEST, "Invalid Telegram webhook payload").into_response();
        }
    };
    tracing::debug!(trace_id = %trace_id, "Telegram webhook payload parsed");

    // JS: requestBody.message || {}
    let message = match payload.message {
        Some(m) => m,
        None => return (StatusCode::OK, "No message").into_response(),
    };

    let chat_id = match message.chat.as_ref().map(|c| c.id) {
        Some(id) => id,
        None => return (StatusCode::BAD_REQUEST, "Invalid Telegram message format").into_response(),
    };
    tracing::info!(trace_id = %trace_id, chat_id, "Extracted Telegram chat_id");

    let reply_to = message.message_id;

    // cek user
    let is_allowed = match tokens::check_user(&st.pool, chat_id).await {
        Ok(v) => v,
        Err(e) => {
            tracing::error!(trace_id = %trace_id, chat_id, "DB error: {:?}", e);
            return (StatusCode::INTERNAL_SERVER_ERROR, "DB error").into_response();
        }
    };
    tracing::info!(
        trace_id = %trace_id,
        chat_id,
        is_allowed,
        "Authorization check completed"
    );

    if !is_allowed {
        tracing::warn!(
            trace_id = %trace_id,
            chat_id,
            "Unauthorized user attempted to use webhook"
        );
        let _ = telegram::send_telegram_message(
            &st.http,
            &st.cfg.bot_token,
            chat_id,
            "Unauthorized user\nPlease contact the admin to get access",
            None,
            None,
            &trace_id,
        ).await;

        let username = message.chat.as_ref().and_then(|c| c.username.clone()).unwrap_or_default();
        let admin_text = format!(
            "Bot was used by an unauthorized user <a href=\"tg://user?id={}\">{}</a>",
            chat_id, username
        );

        let _ = telegram::send_telegram_message(
            &st.http,
            &st.cfg.bot_token,
            st.cfg.admin_chat_id,
            &admin_text,
            None,
            Some("HTML"),
            &trace_id,
        ).await;

        return (StatusCode::OK, "Unauthorized user").into_response();
    }

    // handle upload
    tracing::info!(trace_id = %trace_id, chat_id, "Starting handle_telegram_upload");
    let result_text = match handle_telegram_upload(&st, &message, chat_id, &trace_id).await {
        Ok(t) => {
            tracing::info!(
                trace_id = %trace_id,
                chat_id,
                success = true,
                "handle_telegram_upload finished"
            );
            t
        }
        Err(e) => {
            tracing::error!(trace_id = %trace_id, chat_id, "Upload handling error: {:?}", e);
            tracing::info!(
                trace_id = %trace_id,
                chat_id,
                success = false,
                "handle_telegram_upload finished"
            );
            format!("Upload handling error: {}", e)
        }
    };

    // reply ke user
    let send_res = telegram::send_telegram_message(
        &st.http,
        &st.cfg.bot_token,
        chat_id,
        &result_text,
        reply_to,
        None,
        &trace_id,
    ).await;

    if let Err(e) = send_res {
        // mirip JS: Telegram API error => 502
        tracing::error!(trace_id = %trace_id, chat_id, "Telegram send error: {:?}", e);
        return (StatusCode::BAD_GATEWAY, format!("Error: {}", e)).into_response();
    }
    tracing::info!(trace_id = %trace_id, chat_id, "Telegram reply sent successfully");

    (StatusCode::OK, "Message processed successfully").into_response()
}

#[tracing::instrument(skip(st, message), fields(trace_id = %trace_id))]
async fn handle_telegram_upload(
    st: &AppState,
    message: &TelegramMessage,
    user_id: i64,
    trace_id: &str,
) -> anyhow::Result<String> {
    let (file_id, file_name, media_type) = if let Some(doc) = &message.document {
        (
            doc.file_id.clone(),
            doc.file_name.clone().unwrap_or_else(|| "file".to_string()),
            "document",
        )
    } else if let Some(video) = &message.video {
        let name = video.file_name.clone().unwrap_or_else(|| {
            let d = message.date.unwrap_or(0);
            format!("VID_{}.mp4", d)
        });
        (video.file_id.clone(), name, "video")
    } else if let Some(photos) = &message.photo {
        if photos.is_empty() {
            return Ok("No supported file type found".to_string());
        }
        let last = photos.last().unwrap();
        let d = message.date.unwrap_or(0);
        (last.file_id.clone(), format!("IMG_{}.jpg", d), "photo")
    } else {
        tracing::info!(trace_id = %trace_id, user_id, "No supported file type found");
        return Ok("No supported file type found".to_string());
    };
    tracing::info!(
        trace_id = %trace_id,
        user_id,
        media_type,
        file_name = %file_name,
        "Detected media for upload"
    );

    tracing::info!(trace_id = %trace_id, user_id, "Downloading file from Telegram");
    let (file_bytes, _path) =
        telegram::download_telegram_file(&st.http, &st.cfg.bot_token, &file_id, trace_id).await?;
    tracing::info!(
        trace_id = %trace_id,
        user_id,
        file_size_bytes = file_bytes.len(),
        "Downloaded file from Telegram"
    );

    tracing::info!(trace_id = %trace_id, user_id, "Uploading file to Google Drive");
    let upload_resp = google_drive::upload_file_to_google_drive(
        &st.http,
        &st.pool,
        &st.cfg.google_upload_url,
        user_id,
        file_bytes,
        &file_name,
        trace_id,
    ).await?;
    tracing::info!(
        trace_id = %trace_id,
        user_id,
        status = %upload_resp.status(),
        "Google Drive upload completed"
    );


    Ok(if upload_resp.status().is_success() {
        "Berhasil di Upload".to_string()
    } else {
        "Gagal di Upload".to_string()
    })
}
