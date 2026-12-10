//go:build e2e

package main

import (
	"os"
	"path/filepath"
	"strconv"

	"github.com/ZerGo0/editor/internal/app"
	"github.com/ZerGo0/editor/internal/desktop"
	"github.com/ZerGo0/editor/internal/document"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/egoist/mygo"
	_ "github.com/egoist/mygo/plugins/automation"
)

const (
	userDataEnv    = "EDITOR_E2E_USER_DATA"
	pickedEnv      = "EDITOR_E2E_PICKED_PATHS"
	editLimitEnv   = "EDITOR_E2E_EDIT_LIMIT"
	unfocusedEnv   = "EDITOR_E2E_SHOW_UNFOCUSED"
	transparentEnv = "EDITOR_E2E_TRANSPARENT"
	githubURLEnv   = "EDITOR_E2E_GITHUB_URL"
	githubTokenEnv = "EDITOR_E2E_GITHUB_TOKEN"
	dialogsEnv     = "EDITOR_E2E_DIALOGS"
	nativeEnv      = "EDITOR_E2E_NATIVE"
	acceptDialogs  = "accept"
	trashDirName   = "e2e-trash"
	logsDirName    = "logs"
)

func e2eOptions() app.Options {
	dir := os.Getenv(userDataEnv)
	if dir != "" {
		mygo.App.SetPath(mygo.PathUserData, dir)
		mygo.App.SetPath(mygo.PathLogs, filepath.Join(dir, logsDirName))
	}
	if n, err := strconv.ParseInt(os.Getenv(editLimitEnv), 10, 64); err == nil && n > 0 {
		document.EditLimit = n
	}
	if url := os.Getenv(githubURLEnv); url != "" {
		github.SetOverride(url, os.Getenv(githubTokenEnv))
	}
	trashRoot := dir
	if trashRoot == "" {
		trashRoot = os.TempDir()
	}
	native := os.Getenv(nativeEnv) != ""
	if !native {
		desktop.SetHeadless(desktop.Headless{AcceptDialogs: os.Getenv(dialogsEnv) == acceptDialogs, TrashDir: filepath.Join(trashRoot, trashDirName)})
		mygo.App.SetActivationPolicy(mygo.ActivationPolicyAccessory)
	}
	return app.Options{Hidden: !native, ShowUnfocused: os.Getenv(unfocusedEnv) != "", Transparent: os.Getenv(transparentEnv) != "", DiscardOnClose: true, NoBackups: dir == "", NoMenuAccelerators: !native, PickedPaths: filepath.SplitList(os.Getenv(pickedEnv))}
}
