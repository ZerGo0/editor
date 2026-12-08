package gitui

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	diffCategory              = "Diff"
	nextDifferenceCommand     = "editor.action.accessibleDiffViewer.next"
	previousDifferenceCommand = "editor.action.accessibleDiffViewer.prev"
	nextChangeCommand         = "workbench.action.compareEditor.nextChange"
	previousChangeCommand     = "workbench.action.compareEditor.previousChange"
	openFileCommand           = "git.openFile2"
	noDiffToStep              = "Open a diff first."
	fileScheme                = "file"
	gitScheme                 = "git"
)

func (g *Git) activeView() string {
	if v, ok := g.h.(activeViewer); ok {
		return v.ActiveViewID()
	}
	return ""
}

func (g *Git) DiffContext() (active, focused bool) {
	id := g.activeView()
	if t, ok := g.tabs[id]; ok {
		return true, t.focused
	}
	if t, ok := g.patchTabs[id]; ok {
		return true, t.view.Focused()
	}
	return false, false
}

func (g *Git) DiffResource() (scheme string, right bool) {
	t, ok := g.tabs[g.activeView()]
	if !ok || t.state == nil {
		return "", false
	}
	scheme = fileScheme
	if !t.src.usesWorkTree() {
		scheme = gitScheme
	}
	return scheme, t.focused && t.state.ActiveSide() == editor.DiffNew
}

func (g *Git) stepActiveDiff(delta int) {
	id := g.activeView()
	if t, ok := g.tabs[id]; ok && t.state != nil {
		t.goToChange(delta)
		return
	}
	if t, ok := g.patchTabs[id]; ok {
		t.view.Step(delta)
		return
	}
	g.h.Notify(noDiffToStep)
}

func changeTarget(d *editor.DiffState, delta int) int {
	i, inside := d.CurrentHunk()
	if delta < 0 && !inside {
		return i
	}
	return i + delta
}

func (t *diffTab) changeBlocked(delta int) bool {
	t.caret.Get()
	d := t.shown.Get().state
	if d == nil {
		return true
	}
	target := changeTarget(d, delta)
	return target < 0 || target >= len(d.Hunks())
}

func (t *diffTab) goToChange(delta int) {
	d := t.state
	if d == nil {
		return
	}
	target := changeTarget(d, delta)
	if target < 0 || target >= len(d.Hunks()) {
		return
	}
	d.GoToHunk(target)
	d.Focus()
	t.caret.Set(t.caret.Peek() + 1)
}

func (t *diffTab) changeButton(id, label string, icon *ui.SVG, delta int) {
	info, _ := action.Lookup(id)
	disabled := func() bool { return t.changeBlocked(delta) }
	action.IconButton(icon, label, action.IconOptions{Keys: info.Keys, Disabled: disabled, ID: id}).OnClick(func() { t.goToChange(delta) })
}
