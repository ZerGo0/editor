package shellcmd

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"strings"

	"github.com/ZerGo0/editor/internal/fsutil"
	"github.com/ZerGo0/editor/internal/review"
)

const (
	Name       = "editor"
	marker     = "# Installed by the Editor app."
	scriptPerm = 0o755
	dirPerm    = 0o755
)

var ErrForeign = errors.New("another program already uses this path")

func Path() (string, error) {
	home, err := os.UserHomeDir()
	if err != nil {
		return "", err
	}
	return filepath.Join(home, ".local", "bin", Name), nil
}

func Install(executable string) (string, error) {
	path, err := Path()
	if err != nil {
		return "", err
	}
	if err := checkOwned(path); err != nil {
		return path, err
	}
	if err := os.MkdirAll(filepath.Dir(path), dirPerm); err != nil {
		return path, err
	}
	return path, fsutil.WriteFileAtomic(path, []byte(script(executable)), scriptPerm)
}

func Uninstall() (string, error) {
	path, err := Path()
	if err != nil {
		return "", err
	}
	if err := checkOwned(path); err != nil {
		return path, err
	}
	err = os.Remove(path)
	if errors.Is(err, fs.ErrNotExist) {
		return path, nil
	}
	return path, err
}

func Refresh(executable string) error {
	path, err := Path()
	if err != nil {
		return err
	}
	data, err := os.ReadFile(path)
	if errors.Is(err, fs.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	current, want := string(data), script(executable)
	if current == want || !strings.Contains(current, marker) || !strings.Contains(current, Quote(executable)) {
		return nil
	}
	return fsutil.WriteFileAtomic(path, []byte(want), scriptPerm)
}

func Installed() bool {
	path, err := Path()
	if err != nil {
		return false
	}
	data, err := os.ReadFile(path)
	return err == nil && strings.Contains(string(data), marker)
}

func checkOwned(path string) error {
	data, err := os.ReadFile(path)
	if errors.Is(err, fs.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	if !strings.Contains(string(data), marker) {
		return ErrForeign
	}
	return nil
}

func script(executable string) string {
	exe := Quote(executable)
	return fmt.Sprintf("#!/bin/sh\n%s\ncase \"$1\" in %s) exec %s \"$@\" ;; esac\nnohup %s \"$@\" >/dev/null 2>&1 &\n", marker, strings.Join(review.Commands, "|"), exe, exe)
}

func Quote(s string) string {
	return "'" + strings.ReplaceAll(s, "'", `'\''`) + "'"
}
