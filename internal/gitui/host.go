package gitui

import "github.com/ZerGo0/editor/internal/host"

type Host interface {
	host.Host
	NotifyAction(title, detail, label string, onAction func())
	UnsavedFiles() []string
	SaveFiles(paths []string) bool
	UpdateSetting(key string, value any)
	EditCommitMessage(path string, done func())
	RevealInExplorer(path string)
	ShowSourceControl()
}
