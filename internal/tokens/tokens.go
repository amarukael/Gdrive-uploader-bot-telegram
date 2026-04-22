package tokens

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"

	"github.com/amarukael/Gdrive-uploader-bot-telegram/internal/types"
)

func FetchTokenFromDB(ctx context.Context, pool *pgxpool.Pool, userID int64) (*types.TokenData, error) {
	var tokenJSON []byte
	var tokenText *string
	var folderID *string

	err := pool.QueryRow(
		ctx,
		`
        SELECT
          token as token_json,
          token::text as token_text,
          folder_id
        FROM user_tokens
        WHERE user_id = $1
        LIMIT 1
        `,
		userID,
	).Scan(&tokenJSON, &tokenText, &folderID)
	if errors.Is(err, pgx.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}

	if len(tokenJSON) > 0 {
		var parsed any
		if err := json.Unmarshal(tokenJSON, &parsed); err != nil {
			return nil, err
		}
		return &types.TokenData{Raw: parsed, FolderID: folderID}, nil
	}

	if tokenText != nil {
		var parsed any
		if err := json.Unmarshal([]byte(*tokenText), &parsed); err == nil && parsed != nil {
			return &types.TokenData{Raw: parsed, FolderID: folderID}, nil
		}
	}

	return nil, nil
}

func SaveTokenToDB(ctx context.Context, pool *pgxpool.Pool, userID int64, token *types.TokenData) error {
	payload, err := json.Marshal(token.Raw)
	if err != nil {
		return err
	}

	_, err = pool.Exec(
		ctx,
		`
        UPDATE user_tokens
        SET token = $2, update_at = now()
        WHERE user_id = $1
        `,
		userID,
		string(payload),
	)
	return err
}

func CheckUser(ctx context.Context, pool *pgxpool.Pool, userID int64) (bool, error) {
	var existingUserID int64
	err := pool.QueryRow(
		ctx,
		`
        SELECT user_id
        FROM user_tokens
        WHERE user_id = $1
        LIMIT 1
        `,
		userID,
	).Scan(&existingUserID)
	if errors.Is(err, pgx.ErrNoRows) {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	return true, nil
}
