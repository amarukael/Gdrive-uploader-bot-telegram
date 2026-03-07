use crate::types::*;
use reqwest::{StatusCode, Url};
use serde::Deserialize;
use serde_json::json;

#[derive(Debug)]
pub struct TelegramApiError {
    pub status: StatusCode,
    pub error_code: Option<i64>,
    pub description: Option<String>,
}

#[derive(Debug)]
pub enum TelegramSendError {
    Transport(reqwest::Error),
    Api(TelegramApiError),
}

impl TelegramSendError {
    pub fn status_code(&self) -> Option<StatusCode> {
        match self {
            Self::Transport(_) => None,
            Self::Api(err) => Some(err.status),
        }
    }

    pub fn description(&self) -> Option<&str> {
        match self {
            Self::Transport(_) => None,
            Self::Api(err) => err.description.as_deref(),
        }
    }

    pub fn is_reply_target_error(&self) -> bool {
        let Self::Api(err) = self else {
            return false;
        };

        if err.status != StatusCode::BAD_REQUEST {
            return false;
        }

        let desc = err
            .description
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();

        desc.contains("message to be replied not found")
            || desc.contains("reply_to_message_id")
            || (desc.contains("reply") && desc.contains("not found"))
    }
}

impl std::fmt::Display for TelegramSendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(err) => write!(f, "Telegram transport error: {}", err),
            Self::Api(err) => write!(
                f,
                "Telegram API error (status={} error_code={:?} description={:?})",
                err.status.as_u16(),
                err.error_code,
                err.description
            ),
        }
    }
}

impl std::error::Error for TelegramSendError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transport(err) => Some(err),
            Self::Api(_) => None,
        }
    }
}

#[derive(Debug, Deserialize)]
struct TelegramErrorResponse {
    error_code: Option<i64>,
    description: Option<String>,
}

#[tracing::instrument(skip(client, bot_token, text))]
pub async fn send_telegram_message(
    client: &reqwest::Client,
    bot_token: &str,
    chat_id: i64,
    text: &str,
    reply_to: Option<i64>,
    parse_mode: Option<&str>,
) -> Result<(), TelegramSendError> {
    tracing::info!(
        operation = "send_message",
        endpoint = "sendMessage",
        http_method = "POST",
        chat_id,
        message_id = ?reply_to,
        reply_enabled = reply_to.is_some(),
        "request to telegram"
    );

    let mut body = json!({
        "chat_id": chat_id,
        "text": text
    });

    if let Some(r) = reply_to {
        body["reply_to_message_id"] = json!(r);
    }
    if let Some(pm) = parse_mode {
        body["parse_mode"] = json!(pm);
    }

    let url = format!("https://api.telegram.org/bot{}/sendMessage", bot_token);
    let resp = match client
        .post(url)
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(e) => {
            tracing::error!(
                operation = "send_message",
                endpoint = "sendMessage",
                http_method = "POST",
                chat_id,
                message_id = ?reply_to,
                reply_enabled = reply_to.is_some(),
                success = false,
                error = ?e,
                "response from telegram"
            );
            return Err(TelegramSendError::Transport(e));
        }
    };

    let status = resp.status();
    tracing::info!(
        operation = "send_message",
        endpoint = "sendMessage",
        http_method = "POST",
        chat_id,
        message_id = ?reply_to,
        reply_enabled = reply_to.is_some(),
        status = status.as_u16(),
        success = status.is_success(),
        "response from telegram"
    );

    if !status.is_success() {
        let err_text = resp.text().await.unwrap_or_default();
        let parsed = serde_json::from_str::<TelegramErrorResponse>(&err_text).ok();
        let error_code = parsed.as_ref().and_then(|v| v.error_code);
        let description = parsed.as_ref().and_then(|v| v.description.clone());
        tracing::warn!(
            operation = "send_message",
            endpoint = "sendMessage",
            http_method = "POST",
            chat_id,
            message_id = ?reply_to,
            reply_enabled = reply_to.is_some(),
            status = status.as_u16(),
            success = false,
            telegram_error_description = description.as_deref().unwrap_or("unknown"),
            "response from telegram"
        );
        return Err(TelegramSendError::Api(TelegramApiError {
            status,
            error_code,
            description,
        }));
    }

    Ok(())
}

#[tracing::instrument(skip(client, bot_token))]
pub async fn download_telegram_file(
    client: &reqwest::Client,
    bot_token: &str,
    file_id: &str,
) -> anyhow::Result<(bytes::Bytes, String)> {
    tracing::info!(
        operation = "get_file",
        endpoint = "getFile",
        http_method = "GET",
        file_id = %file_id,
        "request to telegram"
    );
    let get_file_url = format!("https://api.telegram.org/bot{}/getFile?file_id={}", bot_token, file_id);
    let get_file_resp = match client.get(get_file_url).send().await {
        Ok(resp) => resp,
        Err(e) => {
            tracing::error!(
                operation = "get_file",
                endpoint = "getFile",
                http_method = "GET",
                file_id = %file_id,
                success = false,
                error = ?e,
                "response from telegram"
            );
            return Err(e.into());
        }
    };
    let get_file_status = get_file_resp.status();
    tracing::info!(
        operation = "get_file",
        endpoint = "getFile",
        http_method = "GET",
        file_id = %file_id,
        status = get_file_status.as_u16(),
        success = get_file_status.is_success(),
        "response from telegram"
    );
    if !get_file_status.is_success() {
        return Err(anyhow::anyhow!(
            "Failed to get file metadata from Telegram: HTTP {}",
            get_file_status
        ));
    }

    let meta = match get_file_resp.json::<TgGetFileResponse>().await {
        Ok(meta) => meta,
        Err(e) => {
            tracing::error!(
                operation = "get_file",
                endpoint = "getFile",
                http_method = "GET",
                file_id = %file_id,
                success = false,
                error = ?e,
                "response from telegram"
            );
            return Err(e.into());
        }
    };

    if !meta.ok {
        return Err(anyhow::anyhow!("Failed to get file URL from Telegram"));
    }
    let file_path = meta.result.ok_or_else(|| anyhow::anyhow!("Telegram getFile missing result"))?.file_path;

    tracing::info!(
        operation = "download_file",
        endpoint = "file_download",
        http_method = "GET",
        file_path = %file_path,
        "request to telegram"
    );
    let file_url = format!("https://api.telegram.org/file/bot{}/{}", bot_token, file_path);
    let resp = match client.get(Url::parse(&file_url)?).send().await {
        Ok(resp) => resp,
        Err(e) => {
            tracing::error!(
                operation = "download_file",
                endpoint = "file_download",
                http_method = "GET",
                file_path = %file_path,
                success = false,
                error = ?e,
                "response from telegram"
            );
            return Err(e.into());
        }
    };
    let status = resp.status();
    if !status.is_success() {
        tracing::info!(
            operation = "download_file",
            endpoint = "file_download",
            http_method = "GET",
            file_path = %file_path,
            status = status.as_u16(),
            success = false,
            "response from telegram"
        );
        return Err(anyhow::anyhow!("Failed to download telegram file: HTTP {}", status));
    }

    let bytes = match resp.bytes().await {
        Ok(bytes) => bytes,
        Err(e) => {
            tracing::error!(
                operation = "download_file",
                endpoint = "file_download",
                http_method = "GET",
                file_path = %file_path,
                success = false,
                error = ?e,
                "response from telegram"
            );
            return Err(e.into());
        }
    };
    tracing::info!(
        operation = "download_file",
        endpoint = "file_download",
        http_method = "GET",
        file_path = %file_path,
        status = status.as_u16(),
        success = true,
        file_size_bytes = bytes.len(),
        "response from telegram"
    );
    Ok((bytes, file_path))
}
