use crate::types::*;
use reqwest::Url;
use serde_json::json;

#[tracing::instrument(skip(client, bot_token, text), fields(trace_id = %trace_id))]
pub async fn send_telegram_message(
    client: &reqwest::Client,
    bot_token: &str,
    chat_id: i64,
    text: &str,
    reply_to: Option<i64>,
    parse_mode: Option<&str>,
    trace_id: &str,
) -> anyhow::Result<()> {
    tracing::debug!(
        trace_id = %trace_id,
        chat_id,
        has_reply_to = reply_to.is_some(),
        "Sending Telegram message via sendMessage"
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
    let resp = client
        .post(url)
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await?;

    if !resp.status().is_success() {
        let err_text = resp.text().await.unwrap_or_default();
        return Err(anyhow::anyhow!("Telegram API error: {}", err_text));
    }

    tracing::debug!(trace_id = %trace_id, chat_id, "Telegram message sent");
    Ok(())
}

#[tracing::instrument(skip(client, bot_token), fields(trace_id = %trace_id))]
pub async fn download_telegram_file(
    client: &reqwest::Client,
    bot_token: &str,
    file_id: &str,
    trace_id: &str,
) -> anyhow::Result<(bytes::Bytes, String)> {
    // 1) getFile
    tracing::debug!(
        trace_id = %trace_id,
        file_id = %file_id,
        "Requesting Telegram getFile metadata"
    );
    let get_file_url = format!("https://api.telegram.org/bot{}/getFile?file_id={}", bot_token, file_id);
    let meta = client.get(get_file_url).send().await?.json::<TgGetFileResponse>().await?;

    if !meta.ok {
        return Err(anyhow::anyhow!("Failed to get file URL from Telegram"));
    }
    let file_path = meta.result.ok_or_else(|| anyhow::anyhow!("Telegram getFile missing result"))?.file_path;
    tracing::debug!(
        trace_id = %trace_id,
        file_path = %file_path,
        "Resolved Telegram file path"
    );

    // 2) download file bytes
    let file_url = format!("https://api.telegram.org/file/bot{}/{}", bot_token, file_path);
    let resp = client.get(Url::parse(&file_url)?).send().await?;
    if !resp.status().is_success() {
        return Err(anyhow::anyhow!("Failed to download telegram file: HTTP {}", resp.status()));
    }

    let bytes = resp.bytes().await?;
    tracing::info!(
        trace_id = %trace_id,
        file_size_bytes = bytes.len(),
        "Downloaded Telegram file bytes"
    );
    Ok((bytes, file_path))
}
