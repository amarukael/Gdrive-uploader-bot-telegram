package google_drive

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"sync"
	"time"

	"github.com/jackc/pgx/v5/pgxpool"
	"golang.org/x/oauth2"
	"golang.org/x/oauth2/google"
	"google.golang.org/api/drive/v3"
	"google.golang.org/api/googleapi"
	"google.golang.org/api/option"

	"github.com/amarukael/Gdrive-uploader-bot-telegram/internal/tokens"
)

// tokenSaver is a wrapper around an oauth2.TokenSource that saves
// a new token to the database whenever the token is refreshed.
type tokenSaver struct {
	source oauth2.TokenSource
	ctx    context.Context
	pool   *pgxpool.Pool
	userID int64
	mu     sync.Mutex
}

func (ts *tokenSaver) Token() (*oauth2.Token, error) {
	ts.mu.Lock()
	defer ts.mu.Unlock()

	// Get the new token from the underlying source.
	newToken, err := ts.source.Token()
	if err != nil {
		return nil, err
	}

	// Fetch the current token data from the DB to update it.
	tokenData, err := tokens.FetchTokenFromDB(ts.ctx, ts.pool, ts.userID)
	if err != nil {
		slog.Error("Failed to fetch token from DB for saving", "user_id", ts.userID, "error", err)
		// Proceed with the new token, but log the failure to save.
		return newToken, nil
	}
	if tokenData == nil {
		slog.Error("Token data not found in DB for saving", "user_id", ts.userID)
		return newToken, nil
	}

	// Update the access token in our database representation.
	if obj, ok := tokenData.Raw.(map[string]any); ok {
		// Only save if the access token has changed.
		if currentAccessToken, _ := obj["token"].(string); currentAccessToken != newToken.AccessToken {
			slog.Info("Saving refreshed Google access token to DB", "user_id", ts.userID)
			obj["token"] = newToken.AccessToken
			if !newToken.Expiry.IsZero() {
				obj["expiry"] = newToken.Expiry.Format(time.RFC3339)
			}
			if err := tokens.SaveTokenToDB(ts.ctx, ts.pool, ts.userID, tokenData); err != nil {
				slog.Error("Failed to save refreshed token to DB", "user_id", ts.userID, "error", err)
				// Continue anyway, the token is valid for this request.
			}
		}
	}

	return newToken, nil
}

func UploadFileToGoogleDrive(
	ctx context.Context,
	_ *http.Client, // The standard client is not used; the oauth2 client is created instead.
	pool *pgxpool.Pool,
	userID int64,
	fileBytes []byte,
	fileName string,
) (*http.Response, error) {
	slog.Info(
		"request to google",
		"operation", "upload_file",
		"endpoint", "drive_upload",
		"http_method", "POST",
		"user_id", userID,
		"file_name", fileName,
		"file_size_bytes", len(fileBytes),
	)

	tokenData, err := tokens.FetchTokenFromDB(ctx, pool, userID)
	if err != nil {
		return nil, err
	}
	if tokenData == nil {
		return nil, fmt.Errorf("no token data available for user %d", userID)
	}

	// Extract credentials from DB.
	clientID, ok := tokenData.GetStr("client_id")
	if !ok {
		return nil, fmt.Errorf("client_id missing from token data")
	}
	clientSecret, ok := tokenData.GetStr("client_secret")
	if !ok {
		return nil, fmt.Errorf("client_secret missing from token data")
	}
	refreshToken, ok := tokenData.GetStr("refresh_token")
	if !ok {
		return nil, fmt.Errorf("refresh_token missing from token data")
	}
	accessToken, ok := tokenData.GetStr("token")
	if !ok {
		return nil, fmt.Errorf("token (access_token) missing from token data")
	}

	// Create oauth2 config.
	config := &oauth2.Config{
		ClientID:     clientID,
		ClientSecret: clientSecret,
		Endpoint:     google.Endpoint,
	}

	// Create token object from DB data.
	token := &oauth2.Token{
		AccessToken:  accessToken,
		RefreshToken: refreshToken,
	}
	if expiryStr, ok := tokenData.GetStr("expiry"); ok {
		if t, err := time.Parse(time.RFC3339, expiryStr); err == nil {
			token.Expiry = t
		}
	}

	fileMetadata := &drive.File{
		Name: fileName,
	}
	if tokenData.FolderID != nil && *tokenData.FolderID != "" {
		fileMetadata.Parents = []string{*tokenData.FolderID}
	}

	var driveFile *drive.File
	var uploadErr error

	for attempt := 1; attempt <= 2; attempt++ {
		// Create a token source that will auto-refresh and save the new token.
		baseTokenSource := config.TokenSource(ctx, token)
		savingTokenSource := &tokenSaver{
			source: baseTokenSource,
			ctx:    context.Background(), // Use a background context for saving to not be cancelled by the request.
			pool:   pool,
			userID: userID,
		}

		oauthClient := oauth2.NewClient(ctx, savingTokenSource)

		driveService, err := drive.NewService(ctx, option.WithHTTPClient(oauthClient))
		if err != nil {
			return nil, fmt.Errorf("unable to create drive service: %w", err)
		}

		driveFile, uploadErr = driveService.Files.Create(fileMetadata).Media(bytes.NewReader(fileBytes)).Do()
		if uploadErr == nil {
			break
		}

		var googleErr *googleapi.Error
		if errors.As(uploadErr, &googleErr) && googleErr.Code == http.StatusUnauthorized {
			if attempt == 1 {
				slog.Warn("Google Drive upload unauthorized, forcing token refresh", "user_id", userID)
				token.Expiry = time.Now().Add(-1 * time.Hour) // Force expiration
				continue
			}
		}
		break // Max attempts or other error
	}

	if uploadErr != nil {
		slog.Error(
			"response from google",
			"operation", "upload_file",
			"endpoint", "drive_upload",
			"http_method", "POST",
			"user_id", userID,
			"file_name", fileName,
			"success", false,
			"error", uploadErr,
		)
		return nil, fmt.Errorf("failed to upload file to Google Drive: %w", uploadErr)
	}

	slog.Info(
		"response from google",
		"operation", "upload_file",
		"endpoint", "drive_upload",
		"http_method", "POST",
		"user_id", userID,
		"file_name", fileName,
		"file_id", driveFile.Id,
		"success", true,
	)

	// To maintain compatibility with the caller in main.go, which expects an *http.Response,
	// we return a mock successful response. The error path is handled by returning an error.
	return &http.Response{
		StatusCode: http.StatusOK,
		// The body is not read by the caller, so it can be empty.
		Body: io.NopCloser(bytes.NewReader(nil)),
	}, nil
}
