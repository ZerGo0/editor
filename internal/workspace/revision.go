package workspace

import (
	"fmt"
	"slices"
	"strings"

	"github.com/ZerGo0/editor/internal/layout"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

type activityState struct {
	rev      int
	config   int
	versions uint64
	query    string
}

const versionMix = 31

func (w *Workspace) layoutChanged() {
	w.rev.Update(func(n int) int { return n + 1 })
}

func (w *Workspace) configChanged() {
	w.config.Update(func(n int) int { return n + 1 })
}

func (w *Workspace) trackLayout() {
	w.rev.Get()
}

func (w *Workspace) setActive(g *layout.Group) {
	if w.active != g {
		w.active = g
		w.layoutChanged()
	}
}

func (w *Workspace) activityVersion() activityState {
	st := activityState{rev: w.rev.Get(), config: w.config.Get(), query: w.palette.Query()}
	counted := map[*editor.Buffer]bool{}
	for _, g := range w.groupsActiveFirst() {
		if t := g.ActiveTab(); t != nil && t.Editor != nil && !counted[t.Editor.Buffer] {
			counted[t.Editor.Buffer] = true
			st.versions = st.versions*versionMix + t.Editor.Version()
		}
	}
	return st
}

func (w *Workspace) groupsActiveFirst() []*layout.Group {
	groups := slices.Clone(w.layout.Groups())
	if i := slices.Index(groups, w.active); i > 0 {
		groups[0], groups[i] = groups[i], groups[0]
	}
	return groups
}

func (w *Workspace) watchActivity() {
	ui.Watch(w.activity.Get, func(activityState, activityState) { w.afterChange() })
	ui.Watch(w.gitReady, func(bool, bool) { w.publishViewState() })
	ui.Watch(w.diffBases, func(string, string) {
		for _, g := range w.layout.Groups() {
			if t := g.ActiveTab(); t != nil && t.Editor != nil {
				w.applyDiffBase(t)
			}
		}
	})
}

func (w *Workspace) diffBases() string {
	w.activity.Get()
	if w.git == nil {
		return ""
	}
	var b strings.Builder
	for _, g := range w.layout.Groups() {
		if t := g.ActiveTab(); t != nil && t.Editor != nil {
			fmt.Fprintf(&b, "%p;", w.git.Base(t.Path))
		}
	}
	return b.String()
}

func (w *Workspace) afterChange() {
	if w.ensureActiveTabs() {
		w.layoutChanged()
	}
	w.keepEdited()
	for _, g := range w.layout.Groups() {
		if t := g.ActiveTab(); t != nil && t.Editor != nil {
			w.applyDiffBase(t)
			w.decorateCode(t)
			w.scanSymbols(t)
			w.bindDefinition(t.Editor)
		}
	}
	w.syncEdited()
	w.syncTitle()
	w.updateProblems()
	w.syncGoToLine()
	w.trackNavigation()
	w.autoSave(w.focusedTab)
	w.publishViewState()
	w.syncBackups()
	w.syncOutsideWatches()
	w.gitFrame()
}

func (w *Workspace) keepEdited() {
	for _, g := range w.layout.Groups() {
		t := g.ActiveTab()
		if t == nil || !t.Preview {
			continue
		}
		if d := w.doc(t.Path); d != nil && d.Modified() {
			t.Preview = false
			w.layoutChanged()
		}
	}
}

func (w *Workspace) ensureActiveTabs() (created bool) {
	for _, g := range w.layout.Groups() {
		t := g.ActiveTab()
		if t == nil || isVirtual(t.Path) {
			continue
		}
		had := t.Editor != nil
		w.ensureEditor(t)
		created = created || !had && t.Editor != nil
	}
	return created
}
