package config

import (
	"fmt"
	"os"
	"strconv"
)

type AppConfig struct {
	DatabaseURL           string
	BotToken              string
	AdminChatID           int64
	TelegramWebhookSecret string
}

func FromEnv() (AppConfig, error) {
	databaseURL, err := requiredEnv("DATABASE_URL")
	if err != nil {
		return AppConfig{}, err
	}
	botToken, err := requiredEnv("BOT_TOKEN")
	if err != nil {
		return AppConfig{}, err
	}
	adminChatIDRaw, err := requiredEnv("ADMIN_CHAT_ID")
	if err != nil {
		return AppConfig{}, err
	}
	adminChatID, err := strconv.ParseInt(adminChatIDRaw, 10, 64)
	if err != nil {
		return AppConfig{}, err
	}
	telegramWebhookSecret, err := requiredEnv("TELEGRAM_WEBHOOK_SECRET")
	if err != nil {
		return AppConfig{}, err
	}

	return AppConfig{
		DatabaseURL:           databaseURL,
		BotToken:              botToken,
		AdminChatID:           adminChatID,
		TelegramWebhookSecret: telegramWebhookSecret,
	}, nil
}

func requiredEnv(name string) (string, error) {
	value, ok := os.LookupEnv(name)
	if !ok {
		return "", fmt.Errorf("required env var %s is missing", name)
	}
	return value, nil
}
