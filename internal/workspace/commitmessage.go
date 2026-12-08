package workspace

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/document"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/search/finder"
	s "github.com/egoist/mygo/style"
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

func (w *Workspace) commitMessageActions(tab *layout.Tab) {
	if _, ok := w.commitMessages[tab.Path]; !ok {
		return
	}
	ui.Row().Style(s.Position(s.Absolute), s.Right(token.PadPanel.Px()), s.Bottom(token.PadPanel.Px()), s.Gap(token.GapControl.Px())).Children(func() {
		action.Button(discardCommitMessageLabel, action.ButtonOptions{Variant: action.Secondary}).OnClick(func() {
			w.closeCommitMessage(tab.Path, true)
		})
		action.Button(acceptCommitMessageLabel, action.ButtonOptions{Variant: action.Primary}).OnClick(func() {
			w.closeCommitMessage(tab.Path, false)
		})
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
