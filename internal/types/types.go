package types

type TokenData struct {
	Raw      any
	FolderID *string
}

func (t *TokenData) GetStr(key string) (string, bool) {
	obj, ok := t.Raw.(map[string]any)
	if !ok {
		return "", false
	}
	v, ok := obj[key]
	if !ok {
		return "", false
	}
	s, ok := v.(string)
	if !ok {
		return "", false
	}
	return s, true
}

type TelegramWebhook struct {
	Message *TelegramMessage `json:"message"`
}

type TelegramMessage struct {
	MessageID *int64              `json:"message_id"`
	Date      *int64              `json:"date"`
	Chat      *TelegramChat       `json:"chat"`
	Document  *TelegramDocument   `json:"document"`
	Video     *TelegramVideo      `json:"video"`
	Photo     []TelegramPhotoSize `json:"photo"`
}

type TelegramChat struct {
	ID       int64   `json:"id"`
	Username *string `json:"username"`
}

type TelegramDocument struct {
	FileID   string  `json:"file_id"`
	FileName *string `json:"file_name"`
}

type TelegramVideo struct {
	FileID   string  `json:"file_id"`
	FileName *string `json:"file_name"`
}

type TelegramPhotoSize struct {
	FileID string `json:"file_id"`
}

type TgGetFileResponse struct {
	OK     bool          `json:"ok"`
	Result *TgFileResult `json:"result"`
}

type TgFileResult struct {
	FilePath string `json:"file_path"`
}
