package gitui

import (
	"github.com/ZerGo0/editor/internal/git"
	"github.com/egoist/mygo/ui"
)

const (
	jumpToSourceKey  = ui.KeyF4
	showDiffMods     = ui.Super
	showDiffKey      = ui.KeyD
	copyRevisionMods = ui.Super | ui.Alt | ui.Shift
	copyRevisionKey  = ui.KeyC
)

func keyIs(k ui.KeyEvent, mods ui.Modifiers, key ui.Key) bool {
	return k.Key == key && k.Mods == mods
}

func (g *Git) commitFileKeys(k ui.KeyEvent, cm git.Commit, f git.ChangedFile) bool {
	switch {
	case keyIs(k, 0, jumpToSourceKey):
		g.jumpToSource(f.Path)
	case keyIs(k, showDiffMods, showDiffKey):
		g.openDiffWith(commitSource(cm, f), false, true)
	default:
		return false
	}
	return true
}

func copyRevisionShortcut(k ui.KeyEvent, cm git.Commit) bool {
	if !keyIs(k, copyRevisionMods, copyRevisionKey) {
		return false
	}
	ui.Current().WriteClipboard(cm.OID)
	return true
}
