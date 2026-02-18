use crate::tokens::{fetch_token_from_db, save_token_to_db};
use bytes::Bytes;
use reqwest::multipart;
use serde_json::Value;
use sqlx::PgPool;

#[tracing::instrument(skip(client, pool), fields(trace_id = %trace_id))]
pub async fn refresh_access_token(
    client: &reqwest::Client,
    pool: &PgPool,
    user_id: i64,
    trace_id: &str,
) -> anyhow::Result<Value> {
    let token_data = fetch_token_from_db(pool, user_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Token data not found in database"))?;

    let token_uri = token_data
        .get_str("token_uri")
        .ok_or_else(|| anyhow::anyhow!("token_uri missing"))?;
    let client_id = token_data
        .get_str("client_id")
        .ok_or_else(|| anyhow::anyhow!("client_id missing"))?;
    let client_secret = token_data
        .get_str("client_secret")
        .ok_or_else(|| anyhow::anyhow!("client_secret missing"))?;
    let refresh_token = token_data
        .get_str("refresh_token")
        .ok_or_else(|| anyhow::anyhow!("refresh_token missing"))?;

    let params = [
        ("grant_type", "refresh_token"),
        ("client_id", client_id.as_str()),
        ("client_secret", client_secret.as_str()),
        ("refresh_token", refresh_token.as_str()),
    ];

    let resp = client
        .post(token_uri)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .form(&params)
        .send()
        .await?;

    if !resp.status().is_success() {
        tracing::error!(
            trace_id = %trace_id,
            user_id,
            status = %resp.status(),
            "Failed to refresh Google access token"
        );
        return Err(anyhow::anyhow!(
            "Failed to refresh access token: HTTP {}",
            resp.status()
        ));
    }

    tracing::info!(trace_id = %trace_id, user_id, "Google access token refreshed");
    Ok(resp.json::<Value>().await?)
}

/// Upload file ke Google Drive dengan retry max 3x jika 401/403.
/// (Loop-based, no recursion -> FIX E0733)
#[tracing::instrument(skip(client, pool, file_bytes), fields(trace_id = %trace_id))]
pub async fn upload_file_to_google_drive(
    client: &reqwest::Client,
    pool: &PgPool,
    upload_url: &str,
    user_id: i64,
    file_bytes: Bytes,
    file_name: &str,
    trace_id: &str,
) -> anyhow::Result<reqwest::Response> {
    let mut attempts: u8 = 0;

    loop {
        tracing::info!(
            trace_id = %trace_id,
            user_id,
            attempt = attempts + 1,
            file_name = %file_name,
            file_size_bytes = file_bytes.len(),
            "Uploading file to Google Drive"
        );

        let mut token_data = fetch_token_from_db(pool, user_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("No token data available"))?;

        let access_token = token_data
            .get_str("token")
            .ok_or_else(|| anyhow::anyhow!("token(access_token) missing"))?;

        let metadata_json = serde_json::json!({ "name": file_name });

        let form = multipart::Form::new()
            .part(
                "metadata",
                multipart::Part::text(metadata_json.to_string())
                    .mime_str("application/json")?,
            )
            .part(
                "file",
                multipart::Part::bytes(file_bytes.clone().to_vec())
                    .file_name(file_name.to_string()),
            );

        let resp = client
            .post(upload_url)
            .bearer_auth(&access_token)
            .multipart(form)
            .send()
            .await?;

        let status = resp.status().as_u16();
        tracing::info!(
            trace_id = %trace_id,
            user_id,
            attempt = attempts + 1,
            status = status,
            "Google Drive upload response received"
        );

        // Token expired / forbidden -> refresh & retry
        if status == 401 || status == 403 {
            if attempts >= 3 {
                return Err(anyhow::anyhow!(
                    "Failed to upload after token refresh (attempts={})",
                    attempts
                ));
            }

            tracing::warn!(
                trace_id = %trace_id,
                user_id,
                status = status,
                "Google Drive upload unauthorized/forbidden, refreshing access token"
            );
            let refreshed = refresh_access_token(client, pool, user_id, trace_id).await?;
            let new_access = refreshed
                .get("access_token")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("refresh response missing access_token"))?
                .to_string();

            if let Some(obj) = token_data.raw.as_object_mut() {
                obj.insert("token".to_string(), Value::String(new_access));
            }

            save_token_to_db(pool, user_id, &token_data).await?;
            attempts += 1;
            continue;
        }

        if !resp.status().is_success() {
            return Err(anyhow::anyhow!(
                "Failed to upload file to Google Drive: HTTP {}",
                resp.status()
            ));
        }

        return Ok(resp);
    }
}
