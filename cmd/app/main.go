package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgxpool"
	"github.com/joho/godotenv"

	"github.com/amarukael/Gdrive-uploader-bot-telegram/internal/config"
	"github.com/amarukael/Gdrive-uploader-bot-telegram/internal/db"
	googleDriveService "github.com/amarukael/Gdrive-uploader-bot-telegram/internal/services/google_drive"
	telegramService "github.com/amarukael/Gdrive-uploader-bot-telegram/internal/services/telegram"
	"github.com/amarukael/Gdrive-uploader-bot-telegram/internal/tokens"
	"github.com/amarukael/Gdrive-uploader-bot-telegram/internal/types"
)

type appState struct {
	cfg  config.AppConfig
	pool *pgxpool.Pool
	http *http.Client
}

func main() {
	if err := run(); err != nil {
		fmt.Fprintf(os.Stderr, "%v\n", err)
		os.Exit(1)
	}
}

func run() error {
	_ = godotenv.Load()

	logger, closeLogger, err := setupLogger()
	if err != nil {
		return err
	}
	defer closeLogger()
	slog.SetDefault(logger)

	cfg, err := config.FromEnv()
	if err != nil {
		return err
	}

	pool, err := db.NewPool(context.Background(), cfg.DatabaseURL)
	if err != nil {
		return err
	}
	defer pool.Close()

	st := &appState{
		cfg:  cfg,
		pool: pool,
		http: &http.Client{},
	}

	mux := http.NewServeMux()
	mux.Handle("/webhook", withTrace(st, http.HandlerFunc(st.webhook)))

	server := &http.Server{
		Addr:    "0.0.0.0:3000",
		Handler: mux,
	}

	slog.Info("Application is starting...", "address", "0.0.0.0:3000", "admin_chat_id", cfg.AdminChatID)
	err = server.ListenAndServe()
	if err != nil && !errors.Is(err, http.ErrServerClosed) {
		return err
	}
	return nil
}

func (st *appState) webhook(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}

	incomingSecret := r.Header.Get("X-Telegram-Bot-Api-Secret-Token")
	if incomingSecret != st.cfg.TelegramWebhookSecret {
		slog.Warn("Unauthorized webhook request: missing or invalid Telegram secret token header")
		writePlainResponse(w, http.StatusUnauthorized, "Unauthorized")
		return
	}
	slog.Debug("Webhook secret verification passed")

	bodyBytes, err := io.ReadAll(r.Body)
	if err != nil {
		slog.Warn("Failed to read webhook body", "error", err)
		writePlainResponse(w, http.StatusBadRequest, "Invalid webhook body")
		return
	}

	var payload types.TelegramWebhook
	if err := json.Unmarshal(bodyBytes, &payload); err != nil {
		slog.Warn("Failed to parse webhook payload", "error", err)
		writePlainResponse(w, http.StatusBadRequest, "Invalid Telegram webhook payload")
		return
	}
	slog.Debug("Telegram webhook payload parsed")

	if payload.Message == nil {
		writePlainResponse(w, http.StatusOK, "No message")
		return
	}
	message := payload.Message

	if message.Chat == nil {
		writePlainResponse(w, http.StatusBadRequest, "Invalid Telegram message format")
		return
	}
	chatID := message.Chat.ID
	slog.Info(
		"Extracted Telegram chat_id",
		"chat_id", chatID,
		"has_message_id", message.MessageID != nil,
	)

	isAllowed, err := tokens.CheckUser(r.Context(), st.pool, chatID)
	if err != nil {
		slog.Error("DB error", "chat_id", chatID, "error", err)
		writePlainResponse(w, http.StatusInternalServerError, "DB error")
		return
	}
	slog.Info("Authorization check completed", "chat_id", chatID, "is_allowed", isAllowed)

	if !isAllowed {
		slog.Warn("Unauthorized user attempted to use webhook", "chat_id", chatID)

		_ = telegramService.SendTelegramMessage(
			r.Context(),
			st.http,
			st.cfg.BotToken,
			chatID,
			"Unauthorized user\nPlease contact the admin to get access",
			nil,
			nil,
		)

		username := ""
		if message.Chat.Username != nil {
			username = *message.Chat.Username
		}
		adminText := fmt.Sprintf(
			"Bot was used by an unauthorized user <a href=\"tg://user?id=%d\">%s</a>",
			chatID,
			username,
		)
		parseMode := "HTML"

		_ = telegramService.SendTelegramMessage(
			r.Context(),
			st.http,
			st.cfg.BotToken,
			st.cfg.AdminChatID,
			adminText,
			nil,
			&parseMode,
		)

		writePlainResponse(w, http.StatusOK, "Unauthorized user")
		return
	}

	slog.Info("Starting upload step", "chat_id", chatID)
	resultText, err := st.handleTelegramUpload(r.Context(), message, chatID)
	if err != nil {
		slog.Error("Upload handling error", "chat_id", chatID, "error", err)
		slog.Info("Upload step completed", "chat_id", chatID, "upload_success", false)
		resultText = fmt.Sprintf("Upload handling error: %v", err)
	} else {
		slog.Info("Upload step completed", "chat_id", chatID, "upload_success", true)
	}

	var replyTo *int64
	if message.MessageID != nil {
		reply := *message.MessageID
		replyTo = &reply
	}

	err = st.sendStatusMessageWithReplyFallback(r.Context(), chatID, resultText, replyTo)
	if err != nil {
		slog.Error("Telegram send failed", "chat_id", chatID, "error", err)
		writePlainResponse(w, http.StatusBadGateway, fmt.Sprintf("Error: %v", err))
		return
	}
	slog.Info("Telegram send succeeded", "chat_id", chatID)

	writePlainResponse(w, http.StatusOK, "Message processed successfully")
}

func (st *appState) sendStatusMessageWithReplyFallback(
	ctx context.Context,
	chatID int64,
	text string,
	replyTo *int64,
) error {
	slog.Info(
		"First Telegram status send attempt",
		"operation", "status_result_send",
		"chat_id", chatID,
		"message_id", replyTo,
		"reply_enabled", replyTo != nil,
		"fallback_attempt", uint8(0),
	)

	err := telegramService.SendTelegramMessage(
		ctx,
		st.http,
		st.cfg.BotToken,
		chatID,
		text,
		replyTo,
		nil,
	)
	if err == nil {
		slog.Info(
			"Final Telegram send result",
			"operation", "status_result_send",
			"chat_id", chatID,
			"message_id", replyTo,
			"reply_enabled", replyTo != nil,
			"fallback_attempt", uint8(0),
			"success", true,
		)
		return nil
	}

	shouldFallback := replyTo != nil && err.IsReplyTargetError()
	if !shouldFallback {
		slog.Error(
			"Final Telegram send result",
			"operation", "status_result_send",
			"chat_id", chatID,
			"message_id", replyTo,
			"reply_enabled", replyTo != nil,
			"fallback_attempt", uint8(0),
			"status", err.StatusCode(),
			"success", false,
			"telegram_error_description", err.DescriptionText(),
			"error", err,
		)
		return err
	}

	slog.Warn(
		"Fallback triggered because reply target was invalid",
		"operation", "status_result_send",
		"chat_id", chatID,
		"message_id", replyTo,
		"reply_enabled", true,
		"fallback_attempt", uint8(1),
		"status", err.StatusCode(),
		"success", false,
		"telegram_error_description", err.DescriptionText(),
	)

	slog.Info(
		"Second Telegram status send attempt without reply",
		"operation", "status_result_send",
		"chat_id", chatID,
		"message_id", replyTo,
		"reply_enabled", false,
		"fallback_attempt", uint8(1),
	)

	fallbackErr := telegramService.SendTelegramMessage(
		ctx,
		st.http,
		st.cfg.BotToken,
		chatID,
		text,
		nil,
		nil,
	)
	if fallbackErr == nil {
		slog.Info(
			"Final Telegram send result",
			"operation", "status_result_send",
			"chat_id", chatID,
			"message_id", replyTo,
			"reply_enabled", false,
			"fallback_attempt", uint8(1),
			"success", true,
		)
		return nil
	}

	slog.Error(
		"Final Telegram send result",
		"operation", "status_result_send",
		"chat_id", chatID,
		"message_id", replyTo,
		"reply_enabled", false,
		"fallback_attempt", uint8(1),
		"status", fallbackErr.StatusCode(),
		"success", false,
		"telegram_error_description", fallbackErr.DescriptionText(),
		"error", fallbackErr,
	)
	return fallbackErr
}

func (st *appState) handleTelegramUpload(
	ctx context.Context,
	message *types.TelegramMessage,
	userID int64,
) (string, error) {
	var fileID string
	var fileName string
	mediaType := ""

	switch {
	case message.Document != nil:
		fileID = message.Document.FileID
		if message.Document.FileName != nil {
			fileName = *message.Document.FileName
		} else {
			fileName = "file"
		}
		mediaType = "document"
	case message.Video != nil:
		fileID = message.Video.FileID
		if message.Video.FileName != nil {
			fileName = *message.Video.FileName
		} else {
			date := int64(0)
			if message.Date != nil {
				date = *message.Date
			}
			fileName = fmt.Sprintf("VID_%d.mp4", date)
		}
		mediaType = "video"
	case message.Photo != nil:
		if len(message.Photo) == 0 {
			return "No supported file type found", nil
		}
		last := message.Photo[len(message.Photo)-1]
		fileID = last.FileID
		date := int64(0)
		if message.Date != nil {
			date = *message.Date
		}
		fileName = fmt.Sprintf("IMG_%d.jpg", date)
		mediaType = "photo"
	default:
		slog.Info("No supported file type found", "user_id", userID)
		return "No supported file type found", nil
	}

	slog.Info(
		"Detected media for upload",
		"user_id", userID,
		"media_type", mediaType,
		"file_name", fileName,
	)

	slog.Info("Downloading file from Telegram", "user_id", userID)
	fileBytes, _, err := telegramService.DownloadTelegramFile(ctx, st.http, st.cfg.BotToken, fileID)
	if err != nil {
		return "", err
	}
	slog.Info("Downloaded file from Telegram", "user_id", userID, "file_size_bytes", len(fileBytes))

	slog.Info("Uploading file to Google Drive", "user_id", userID)
	uploadResp, err := googleDriveService.UploadFileToGoogleDrive(
		ctx,
		st.http,
		st.pool,
		userID,
		fileBytes,
		fileName,
	)
	if err != nil {
		return "", err
	}
	defer uploadResp.Body.Close()

	slog.Info("Google Drive upload completed", "user_id", userID, "status", uploadResp.Status)

	if uploadResp.StatusCode >= 200 && uploadResp.StatusCode < 300 {
		return "Berhasil di Upload", nil
	}
	return "Gagal di Upload", nil
}

func writePlainResponse(w http.ResponseWriter, status int, body string) {
	w.WriteHeader(status)
	_, _ = io.WriteString(w, body)
}

type statusRecorder struct {
	http.ResponseWriter
	status int
	body   *bytes.Buffer
}

func (r *statusRecorder) WriteHeader(statusCode int) {
	r.status = statusCode
	r.ResponseWriter.WriteHeader(statusCode)
}

func (r *statusRecorder) Write(b []byte) (int, error) {
	if r.body != nil {
		r.body.Write(b)
	}
	return r.ResponseWriter.Write(b)
}

type traceContextKey struct{}

func withTrace(st *appState, next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		traceID := r.Header.Get("x-request-id")
		if traceID == "" {
			traceID = uuid.NewString()
		}

		rec := &statusRecorder{ResponseWriter: w, status: http.StatusOK, body: &bytes.Buffer{}}
		rec.Header().Set("x-request-id", traceID)

		requestLogger := slog.With(
			"method", r.Method,
			"uri", r.URL.String(),
			"trace_id", traceID,
		)

		var reqBody []byte
		if r.Body != nil {
			reqBody, _ = io.ReadAll(r.Body)
			r.Body = io.NopCloser(bytes.NewBuffer(reqBody))
		}

		requestLogger.Info(
			"request initiate",
			"http_method", r.Method,
			"path", r.URL.Path,
			"url", r.URL.String(),
			"headers", r.Header,
			"request_body", string(reqBody),
		)

		start := time.Now()
		defer func() {
			if recovered := recover(); recovered != nil {
				latency := time.Since(start)
				requestLogger.Error(
					"request failure",
					"failure_classification", "panic",
					"latency_ms", latency.Milliseconds(),
				)
				requestLogger.Info(
					"response final",
					"status", http.StatusInternalServerError,
					"success", false,
					"latency_ms", latency.Milliseconds(),
					"response_body", rec.body.String(),
				)
				rec.WriteHeader(http.StatusInternalServerError)
			}
		}()

		ctx := context.WithValue(r.Context(), traceContextKey{}, traceID)
		next.ServeHTTP(rec, r.WithContext(ctx))

		latency := time.Since(start)
		success := rec.status >= 200 && rec.status < 300
		requestLogger.Info(
			"response final",
			"status", rec.status,
			"success", success,
			"latency_ms", latency.Milliseconds(),
			"response_body", rec.body.String(),
		)
		if rec.status >= 500 {
			requestLogger.Error(
				"request failure",
				"failure_classification", "server_error",
				"latency_ms", latency.Milliseconds(),
			)
		}
	})
}

func setupLogger() (*slog.Logger, func(), error) {
	level := parseRustLogLevel(os.Getenv("RUST_LOG"))

	writer, err := newDailyFileWriter("logs", "app.log")
	if err != nil {
		return nil, nil, err
	}

	handler := slog.NewTextHandler(io.MultiWriter(os.Stdout, writer), &slog.HandlerOptions{
		Level:     level,
		AddSource: true,
	})
	logger := slog.New(handler)
	return logger, func() { _ = writer.Close() }, nil
}

func parseRustLogLevel(raw string) slog.Level {
	if raw == "" {
		return slog.LevelInfo
	}
	value := strings.ToLower(strings.TrimSpace(raw))
	switch {
	case strings.Contains(value, "trace"):
		return slog.LevelDebug
	case strings.Contains(value, "debug"):
		return slog.LevelDebug
	case strings.Contains(value, "info"):
		return slog.LevelInfo
	case strings.Contains(value, "warn"):
		return slog.LevelWarn
	case strings.Contains(value, "error"):
		return slog.LevelError
	default:
		return slog.LevelInfo
	}
}

type dailyFileWriter struct {
	dir      string
	baseName string

	mu          sync.Mutex
	currentDate string
	file        *os.File
}

func newDailyFileWriter(dir, baseName string) (*dailyFileWriter, error) {
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return nil, err
	}
	return &dailyFileWriter{dir: dir, baseName: baseName}, nil
}

func (w *dailyFileWriter) Write(p []byte) (int, error) {
	w.mu.Lock()
	defer w.mu.Unlock()

	today := time.Now().Format("2006-01-02")
	if w.file == nil || w.currentDate != today {
		if err := w.rotate(today); err != nil {
			return 0, err
		}
	}
	return w.file.Write(p)
}

func (w *dailyFileWriter) Close() error {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.file == nil {
		return nil
	}
	err := w.file.Close()
	w.file = nil
	w.currentDate = ""
	return err
}

func (w *dailyFileWriter) rotate(date string) error {
	if w.file != nil {
		if err := w.file.Close(); err != nil {
			return err
		}
	}

	filePath := filepath.Join(w.dir, fmt.Sprintf("%s.%s", w.baseName, date))
	f, err := os.OpenFile(filePath, os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o644)
	if err != nil {
		return err
	}

	w.file = f
	w.currentDate = date
	return nil
}
