package telegram

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/url"
	"strings"

	"github.com/amarukael/Gdrive-uploader-bot-telegram/internal/types"
)

type TelegramAPIError struct {
	Status      int
	ErrorCode   *int64
	Description *string
}

type SendError struct {
	TransportErr error
	APIErr       *TelegramAPIError
}

func (e *SendError) Error() string {
	if e == nil {
		return ""
	}
	if e.TransportErr != nil {
		return fmt.Sprintf("Telegram transport error: %v", e.TransportErr)
	}
	if e.APIErr != nil {
		return fmt.Sprintf(
			"Telegram API error (status=%d error_code=%v description=%v)",
			e.APIErr.Status,
			e.APIErr.ErrorCode,
			e.APIErr.Description,
		)
	}
	return "Telegram unknown error"
}

func (e *SendError) Unwrap() error {
	if e == nil {
		return nil
	}
	return e.TransportErr
}

func (e *SendError) StatusCode() *int {
	if e == nil || e.APIErr == nil {
		return nil
	}
	status := e.APIErr.Status
	return &status
}

func (e *SendError) DescriptionText() *string {
	if e == nil || e.APIErr == nil {
		return nil
	}
	return e.APIErr.Description
}

func (e *SendError) IsReplyTargetError() bool {
	if e == nil || e.APIErr == nil {
		return false
	}
	if e.APIErr.Status != http.StatusBadRequest {
		return false
	}
	desc := ""
	if e.APIErr.Description != nil {
		desc = strings.ToLower(*e.APIErr.Description)
	}

	return strings.Contains(desc, "message to be replied not found") ||
		strings.Contains(desc, "reply_to_message_id") ||
		(strings.Contains(desc, "reply") && strings.Contains(desc, "not found"))
}

type telegramErrorResponse struct {
	ErrorCode   *int64  `json:"error_code"`
	Description *string `json:"description"`
}

func SendTelegramMessage(
	ctx context.Context,
	client *http.Client,
	botToken string,
	chatID int64,
	text string,
	replyTo *int64,
	parseMode *string,
) *SendError {
	slog.Info(
		"request to telegram",
		"operation", "send_message",
		"endpoint", "sendMessage",
		"http_method", "POST",
		"chat_id", chatID,
		"message_id", replyTo,
		"reply_enabled", replyTo != nil,
	)

	body := map[string]any{
		"chat_id": chatID,
		"text":    text,
	}
	if replyTo != nil {
		body["reply_to_message_id"] = *replyTo
	}
	if parseMode != nil {
		body["parse_mode"] = *parseMode
	}

	encoded, err := json.Marshal(body)
	if err != nil {
		return &SendError{TransportErr: err}
	}

	urlText := fmt.Sprintf("https://api.telegram.org/bot%s/sendMessage", botToken)
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, urlText, strings.NewReader(string(encoded)))
	if err != nil {
		return &SendError{TransportErr: err}
	}
	req.Header.Set("Content-Type", "application/json")

	resp, err := client.Do(req)
	if err != nil {
		slog.Error(
			"response from telegram",
			"operation", "send_message",
			"endpoint", "sendMessage",
			"http_method", "POST",
			"chat_id", chatID,
			"message_id", replyTo,
			"reply_enabled", replyTo != nil,
			"success", false,
			"error", err,
		)
		return &SendError{TransportErr: err}
	}
	defer resp.Body.Close()

	slog.Info(
		"response from telegram",
		"operation", "send_message",
		"endpoint", "sendMessage",
		"http_method", "POST",
		"chat_id", chatID,
		"message_id", replyTo,
		"reply_enabled", replyTo != nil,
		"status", resp.StatusCode,
		"success", resp.StatusCode >= 200 && resp.StatusCode < 300,
	)

	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		errText, _ := io.ReadAll(resp.Body)
		var parsed telegramErrorResponse
		_ = json.Unmarshal(errText, &parsed)

		desc := "unknown"
		if parsed.Description != nil {
			desc = *parsed.Description
		}
		slog.Warn(
			"response from telegram",
			"operation", "send_message",
			"endpoint", "sendMessage",
			"http_method", "POST",
			"chat_id", chatID,
			"message_id", replyTo,
			"reply_enabled", replyTo != nil,
			"status", resp.StatusCode,
			"success", false,
			"telegram_error_description", desc,
		)
		return &SendError{APIErr: &TelegramAPIError{Status: resp.StatusCode, ErrorCode: parsed.ErrorCode, Description: parsed.Description}}
	}

	return nil
}

func DownloadTelegramFile(
	ctx context.Context,
	client *http.Client,
	botToken string,
	fileID string,
) ([]byte, string, error) {
	slog.Info(
		"request to telegram",
		"operation", "get_file",
		"endpoint", "getFile",
		"http_method", "GET",
		"file_id", fileID,
	)

	getFileURL := fmt.Sprintf("https://api.telegram.org/bot%s/getFile?file_id=%s", botToken, fileID)
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, getFileURL, nil)
	if err != nil {
		return nil, "", err
	}
	getFileResp, err := client.Do(req)
	if err != nil {
		slog.Error(
			"response from telegram",
			"operation", "get_file",
			"endpoint", "getFile",
			"http_method", "GET",
			"file_id", fileID,
			"success", false,
			"error", err,
		)
		return nil, "", err
	}
	defer getFileResp.Body.Close()

	slog.Info(
		"response from telegram",
		"operation", "get_file",
		"endpoint", "getFile",
		"http_method", "GET",
		"file_id", fileID,
		"status", getFileResp.StatusCode,
		"success", getFileResp.StatusCode >= 200 && getFileResp.StatusCode < 300,
	)

	if getFileResp.StatusCode < 200 || getFileResp.StatusCode >= 300 {
		return nil, "", fmt.Errorf("Failed to get file metadata from Telegram: HTTP %s", getFileResp.Status)
	}

	var meta types.TgGetFileResponse
	if err := json.NewDecoder(getFileResp.Body).Decode(&meta); err != nil {
		slog.Error(
			"response from telegram",
			"operation", "get_file",
			"endpoint", "getFile",
			"http_method", "GET",
			"file_id", fileID,
			"success", false,
			"error", err,
		)
		return nil, "", err
	}

	if !meta.OK {
		return nil, "", fmt.Errorf("Failed to get file URL from Telegram")
	}
	if meta.Result == nil {
		return nil, "", fmt.Errorf("Telegram getFile missing result")
	}
	filePath := meta.Result.FilePath

	slog.Info(
		"request to telegram",
		"operation", "download_file",
		"endpoint", "file_download",
		"http_method", "GET",
		"file_path", filePath,
	)

	fileURL := fmt.Sprintf("https://api.telegram.org/file/bot%s/%s", botToken, filePath)
	parsedURL, err := url.Parse(fileURL)
	if err != nil {
		return nil, "", err
	}
	downloadReq, err := http.NewRequestWithContext(ctx, http.MethodGet, parsedURL.String(), nil)
	if err != nil {
		return nil, "", err
	}
	resp, err := client.Do(downloadReq)
	if err != nil {
		slog.Error(
			"response from telegram",
			"operation", "download_file",
			"endpoint", "file_download",
			"http_method", "GET",
			"file_path", filePath,
			"success", false,
			"error", err,
		)
		return nil, "", err
	}
	defer resp.Body.Close()

	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		slog.Info(
			"response from telegram",
			"operation", "download_file",
			"endpoint", "file_download",
			"http_method", "GET",
			"file_path", filePath,
			"status", resp.StatusCode,
			"success", false,
		)
		return nil, "", fmt.Errorf("Failed to download telegram file: HTTP %s", resp.Status)
	}

	fileBytes, err := io.ReadAll(resp.Body)
	if err != nil {
		slog.Error(
			"response from telegram",
			"operation", "download_file",
			"endpoint", "file_download",
			"http_method", "GET",
			"file_path", filePath,
			"success", false,
			"error", err,
		)
		return nil, "", err
	}

	slog.Info(
		"response from telegram",
		"operation", "download_file",
		"endpoint", "file_download",
		"http_method", "GET",
		"file_path", filePath,
		"status", resp.StatusCode,
		"success", true,
		"file_size_bytes", len(fileBytes),
	)

	return fileBytes, filePath, nil
}
