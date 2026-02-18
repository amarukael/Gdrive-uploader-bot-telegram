use sqlx::PgPool;
use serde_json::Value;
use crate::types::TokenData;

pub async fn fetch_token_from_db(pool: &PgPool, user_id: i64) -> anyhow::Result<Option<TokenData>> {
    // token bisa jsonb atau text berisi JSON; kita ambil sebagai Value bila bisa.
    let row: Option<(Option<Value>, Option<String>)> = sqlx::query_as(
        r#"
        SELECT
          token as token_json,
          token::text as token_text
        FROM tb_m_token
        WHERE user_id = $1
        LIMIT 1
        "#
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    let Some((token_json, token_text)) = row else {
        return Ok(None);
    };

    // Prioritas: jsonb langsung
    if let Some(v) = token_json {
        return Ok(Some(TokenData { raw: v }));
    }

    // Fallback: parse text JSON
    if let Some(s) = token_text {
        let parsed: Value = serde_json::from_str(&s).unwrap_or(Value::Null);
        if !parsed.is_null() {
            return Ok(Some(TokenData { raw: parsed }));
        }
    }

    Ok(None)
}

pub async fn save_token_to_db(pool: &PgPool, user_id: i64, token: &TokenData) -> anyhow::Result<()> {
    sqlx::query(
        r#"
        UPDATE tb_m_token
        SET token = $2, update_at = now()
        WHERE user_id = $1
        "#
    )
    .bind(user_id)
    .bind(&token.raw)
    .execute(pool)
    .await?;

    Ok(())
}

pub async fn check_user(pool: &PgPool, user_id: i64) -> anyhow::Result<bool> {
    let exists: Option<(i64,)> = sqlx::query_as(
        r#"
        SELECT user_id
        FROM tb_m_token
        WHERE user_id = $1
        LIMIT 1
        "#
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    Ok(exists.is_some())
}