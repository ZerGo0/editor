package git

import (
	"context"
	"errors"
	"strings"
)

var (
	ErrEmptyMessage          = errors.New("git: empty commit message")
	ErrCommitMessageAborted  = errors.New("git: commit aborted because the message is empty")
	ErrUserConfigMissing     = errors.New("git: user.name or user.email is not configured")
	emptyMessageAbortMarker  = "Aborting commit due to empty commit message"
	userConfigMissingMarkers = []string{"Please tell me who you are", "no email was given", "empty ident name"}
)

type CommitOptions struct {
	Message    string
	Amend      bool
	SignOff    bool
	AllowEmpty bool
	NoVerify   bool
	GPGSign    bool
	Edit       func(path string) bool
}

func (r *Repo) Commit(ctx context.Context, o CommitOptions) (string, error) {
	if strings.TrimSpace(o.Message) == "" && !o.Amend && o.Edit == nil {
		return "", ErrEmptyMessage
	}
	args := []string{"-c", "user.useConfigOnly=true", "commit", "--quiet"}
	var c call
	switch {
	case o.Message != "":
		args = append(args, "--allow-empty-message", "--file", "-")
		c.stdin = strings.NewReader(o.Message)
	case o.Edit != nil:
	case o.Amend:
		args = append(args, "--no-edit")
	}
	if o.Amend {
		args = append(args, "--amend")
	}
	if o.SignOff {
		args = append(args, "--signoff")
	}
	if o.GPGSign {
		args = append(args, "-S")
	}
	if o.AllowEmpty {
		args = append(args, "--allow-empty")
	}
	if o.NoVerify {
		args = append(args, "--no-verify")
	}
	var err error
	if o.Edit != nil && o.Message == "" {
		err = withEditor(ctx, o.Edit, func(env []string) error {
			c.env = env
			_, err := r.run(ctx, c, args...)
			return err
		})
	} else {
		_, err = r.run(ctx, c, args...)
	}
	if err != nil {
		return "", commitError(err)
	}
	return r.readText(ctx, "rev-parse", "HEAD")
}

func commitError(err error) error {
	var ge *Error
	if !errors.As(err, &ge) {
		return err
	}
	if strings.Contains(ge.Stderr, emptyMessageAbortMarker) {
		return ErrCommitMessageAborted
	}
	for _, m := range userConfigMissingMarkers {
		if strings.Contains(ge.Stderr, m) {
			return errors.Join(ErrUserConfigMissing, err)
		}
	}
	return err
}

func (r *Repo) StageAll(ctx context.Context, trackedOnly bool) error {
	mode := "-A"
	if trackedOnly {
		mode = "-u"
	}
	_, err := r.write(ctx, "add", mode, "--", ".")
	return err
}

func (r *Repo) UndoRootCommit(ctx context.Context) error {
	if _, err := r.write(ctx, "update-ref", "-d", "HEAD"); err != nil {
		return err
	}
	_, err := r.write(ctx, "rm", "--cached", "-r", "-q", "--", ".")
	return err
}
