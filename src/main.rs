mod config;
mod db;
mod tokens;
mod services;
mod types;

use axum::{routing::post, extract::State, Json, http::StatusCode, response::IntoResponse, Router};
use config::AppConfig;
use services::{telegram, google_drive};
use sqlx::PgPool;
use types::*;

#[derive(Clone)]
struct AppState {
    cfg: AppConfig,
    pool: PgPool,
    http: reqwest::Client,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let cfg = AppConfig::from_env()?;
    let pool = db::new_pool(&cfg.database_url).await?;
    let http = reqwest::Client::new();

    let state = AppState { cfg, pool, http };

    let app = Router::new()
        .route("/webhook", post(webhook))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await?;
    tracing::info!("Listening on :3000");
    axum::serve(listener, app).await?;

    Ok(())
}

async fn webhook(
    State(st): State<AppState>,
    Json(payload): Json<TelegramWebhook>,
) -> impl IntoResponse {
    // JS: requestBody.message || {}
    let message = match payload.message {
        Some(m) => m,
        None => return (StatusCode::OK, "No message").into_response(),
    };

    let chat_id = match message.chat.as_ref().map(|c| c.id) {
        Some(id) => id,
        None => return (StatusCode::BAD_REQUEST, "Invalid Telegram message format").into_response(),
    };

    let reply_to = message.message_id;

    // cek user
    let is_allowed = match tokens::check_user(&st.pool, chat_id).await {
        Ok(v) => v,
        Err(e) => {
            tracing::error!("DB error: {:?}", e);
            return (StatusCode::INTERNAL_SERVER_ERROR, "DB error").into_response();
        }
    };

    if !is_allowed {
        let _ = telegram::send_telegram_message(
            &st.http,
            &st.cfg.bot_token,
            chat_id,
            "Unauthorized user\nPlease contact the admin to get access",
            None,
            None,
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
        ).await;

        return (StatusCode::OK, "Unauthorized user").into_response();
    }

    // handle upload
    let result_text = match handle_telegram_upload(&st, &message, chat_id).await {
        Ok(t) => t,
        Err(e) => {
            tracing::error!("Upload handling error: {:?}", e);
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
    ).await;

    if let Err(e) = send_res {
        // mirip JS: Telegram API error => 502
        tracing::error!("Telegram send error: {:?}", e);
        return (StatusCode::BAD_GATEWAY, format!("Error: {}", e)).into_response();
    }

    (StatusCode::OK, "Message processed successfully").into_response()
}

async fn handle_telegram_upload(st: &AppState, message: &TelegramMessage, user_id: i64) -> anyhow::Result<String> {
    let (file_id, file_name) = if let Some(doc) = &message.document {
        (doc.file_id.clone(), doc.file_name.clone().unwrap_or_else(|| "file".to_string()))
    } else if let Some(video) = &message.video {
        let name = video.file_name.clone().unwrap_or_else(|| {
            let d = message.date.unwrap_or(0);
            format!("VID_{}.mp4", d)
        });
        (video.file_id.clone(), name)
    } else if let Some(photos) = &message.photo {
        if photos.is_empty() {
            return Ok("No supported file type found".to_string());
        }
        let last = photos.last().unwrap();
        let d = message.date.unwrap_or(0);
        (last.file_id.clone(), format!("IMG_{}.jpg", d))
    } else {
        return Ok("No supported file type found".to_string());
    };

    let (file_bytes, _path) = telegram::download_telegram_file(&st.http, &st.cfg.bot_token, &file_id).await?;

    let upload_resp = google_drive::upload_file_to_google_drive(
        &st.http,
        &st.pool,
        &st.cfg.google_upload_url,
        user_id,
        file_bytes,
        &file_name,
    ).await?;


    Ok(if upload_resp.status().is_success() {
        "Berhasil di Upload".to_string()
    } else {
        "Gagal di Upload".to_string()
    })
}
