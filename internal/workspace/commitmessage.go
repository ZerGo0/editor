package workspace

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/document"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/search/finder"
	"github.com/egoist/mygo/ui"
)

const (
	acceptCommitMessageLabel  = "Commit"
	discardCommitMessageLabel = "Cancel"
)

func (w *Workspace) EditCommitMessage(path string, done func()) {
	if w.commitMessages == nil {
		w.commitMessages = map[string]func(){}
	}
	w.commitMessages[path] = done
	w.openLocation(finder.Location{Path: path}, finder.OpenOptions{Focus: true})
}

func (w *Workspace) finishCommitMessages(open map[string]bool) {
	for path, done := range w.commitMessages {
		if !open[path] {
			delete(w.commitMessages, path)
			done()
		}
	}
}

func (w *Workspace) commitMessageActions(c *ui.Context, tab *layout.Tab) {
	if _, ok := w.commitMessages[tab.Path]; !ok {
		return
	}
	ui.Row(c).Absolute().Right(token.PadPanel.Px()).Bottom(token.PadPanel.Px()).Gap(token.GapControl.Px()).Children(func() {
		if action.Button(c, discardCommitMessageLabel, action.ButtonOptions{Variant: action.Secondary}).Clicked() {
			w.closeCommitMessage(tab.Path, true)
		}
		if action.Button(c, acceptCommitMessageLabel, action.ButtonOptions{Variant: action.Primary}).Clicked() {
			w.closeCommitMessage(tab.Path, false)
		}
	})
}

func (w *Workspace) closeCommitMessage(path string, discard bool) {
	if d := w.doc(path); d != nil {
		if discard {
			d.Buffer.Set("")
		}
		if d.Modified() && !w.save([]*document.Document{d}) {
			return
		}
	}
	for _, g := range w.layout.Groups() {
		var tabs []*layout.Tab
		for _, t := range g.Tabs {
			if t.Path == path {
				tabs = append(tabs, t)
			}
		}
		if len(tabs) > 0 {
			w.removeTabs(g, tabs)
		}
	}
}
