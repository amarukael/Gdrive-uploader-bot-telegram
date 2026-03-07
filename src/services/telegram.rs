use crate::types::*;
use reqwest::Url;
use serde_json::json;

#[tracing::instrument(skip(client, bot_token, text))]
pub async fn send_telegram_message(
    client: &reqwest::Client,
    bot_token: &str,
    chat_id: i64,
    text: &str,
    reply_to: Option<i64>,
    parse_mode: Option<&str>,
) -> anyhow::Result<()> {
    tracing::info!(
        operation = "send_message",
        endpoint = "sendMessage",
        http_method = "POST",
        chat_id,
        has_reply_to = reply_to.is_some(),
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
                success = false,
                error = ?e,
                "response from telegram"
            );
            return Err(e.into());
        }
    };

    let status = resp.status();
    tracing::info!(
        operation = "send_message",
        endpoint = "sendMessage",
        http_method = "POST",
        chat_id,
        status = status.as_u16(),
        success = status.is_success(),
        "response from telegram"
    );

    if !status.is_success() {
        let err_text = resp.text().await.unwrap_or_default();
        return Err(anyhow::anyhow!("Telegram API error: {}", err_text));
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
