use std::env;

#[derive(Clone)]
pub struct AppConfig {
    pub database_url: String,
    pub bot_token: String,
    pub admin_chat_id: i64,
    pub google_upload_url: String,
    pub telegram_webhook_secret: String,
}

impl AppConfig {
    pub fn from_env() -> anyhow::Result<Self> {
        let database_url = env::var("DATABASE_URL")?;
        let bot_token = env::var("BOT_TOKEN")?;
        let admin_chat_id = env::var("ADMIN_CHAT_ID")?.parse::<i64>()?;
        let telegram_webhook_secret = env::var("TELEGRAM_WEBHOOK_SECRET")?;
        let google_upload_url =
            env::var("GOOGLE_UPLOAD_URL").unwrap_or_else(|_| {
                "https://www.googleapis.com/upload/drive/v3/files?uploadType=multipart".to_string()
            });

        Ok(Self { database_url, bot_token, admin_chat_id, google_upload_url, telegram_webhook_secret })
    }
}
