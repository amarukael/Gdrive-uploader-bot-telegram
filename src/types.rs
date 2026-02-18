use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenData {
    // struktur token kamu fleksibel, jadi kita simpan JSON utuh
    #[serde(flatten)]
    pub raw: Value,
}

impl TokenData {
    pub fn get_str(&self, key: &str) -> Option<String> {
        self.raw.get(key).and_then(|v| v.as_str()).map(|s| s.to_string())
    }
}

#[derive(Debug, Deserialize)]
pub struct TelegramWebhook {
    pub message: Option<TelegramMessage>,
}

#[derive(Debug, Deserialize)]
pub struct TelegramMessage {
    pub message_id: Option<i64>,
    pub date: Option<i64>,
    pub chat: Option<TelegramChat>,

    pub document: Option<TelegramDocument>,
    pub video: Option<TelegramVideo>,
    pub photo: Option<Vec<TelegramPhotoSize>>,
}

#[derive(Debug, Deserialize)]
pub struct TelegramChat {
    pub id: i64,
    pub username: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TelegramDocument {
    pub file_id: String,
    pub file_name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TelegramVideo {
    pub file_id: String,
    pub file_name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TelegramPhotoSize {
    pub file_id: String,
}

#[derive(Debug, Deserialize)]
pub struct TgGetFileResponse {
    pub ok: bool,
    pub result: Option<TgFileResult>,
}

#[derive(Debug, Deserialize)]
pub struct TgFileResult {
    pub file_path: String,
}
