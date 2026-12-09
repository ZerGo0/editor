package ghshared

import (
	"context"
	"time"

	"github.com/ZerGo0/editor/internal/desktop"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/github"
)

type Env[B, L any] struct {
	Token      func(ctx context.Context, host string) (string, error)
	NewBackend func(host, token string) B
	OpenLocal  func(ctx context.Context, dir string) (L, error)
	OpenURL    func(url string) error
	Copy       func(text string)
	Now        func() time.Time
}

func DefaultEnv[B, L any](newBackend func(host, token string) B, wrap func(*git.Repo) L) Env[B, L] {
	return Env[B, L]{
		Token:      github.Token,
		NewBackend: newBackend,
		OpenLocal:  LocalOpener(wrap),
		OpenURL:    desktop.OpenExternal,
		Copy:       desktop.WriteText,
		Now:        time.Now,
	}
}
