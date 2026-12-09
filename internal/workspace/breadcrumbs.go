package workspace

import (
	"os"
	"path/filepath"
	"slices"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/chrome"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/fsutil"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/problems"
	"github.com/ZerGo0/editor/internal/search/symbols"
	"github.com/ZerGo0/editor/internal/session"
	"github.com/ZerGo0/editor/internal/workspace/tablabel"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	breadcrumbLabel = "Breadcrumbs"
	maxCrumbEntries = 200
)

type crumbFocus struct {
	focus, menu *ui.Signal[bool]
}

type crumbKey struct {
	tab    *layout.Tab
	path   string
	symbol string
	active bool
}

type symbolEntry struct {
	version uint64
	running bool
	syms    []symbols.Symbol
}

func (w *Workspace) breadcrumbs(g *layout.Group) {
	ui.DynamicOn(func() crumbKey { return w.crumbKeyOf(g) }, func(k crumbKey) {
		if k.tab == nil || !onDisk(k.tab.Path) {
			return
		}
		w.crumbRow(g, k)
	})
}

func (w *Workspace) crumbKeyOf(g *layout.Group) crumbKey {
	w.activity.Get()
	tab := g.ActiveTab()
	if tab == nil {
		return crumbKey{}
	}
	return crumbKey{tab: tab, path: tab.Path, symbol: w.symbolName(tab), active: g == w.active}
}

func (w *Workspace) crumbRow(g *layout.Group, k crumbKey) {
	tab := k.tab
	p := token.Of()
	segments, dirs := w.crumbPath(tab.Path)
	crumbs := make([]chrome.Crumb, 0, len(segments)+1)
	for i, seg := range segments {
		last := i == len(segments)-1
		dir := dirs[i]
		cr := chrome.Crumb{Label: tablabel.LTR(seg), Leading: func() { icons.FileIcon(seg, !last, false, token.IconSize.Px()) }}
		if last {
			cr.Menu = func(m *ui.Menu) { w.fileCrumbMenu(m, g, tab) }
		} else {
			cr.Menu = func(m *ui.Menu) { w.folderCrumbMenu(m, dir) }
		}
		crumbs = append(crumbs, cr)
	}
	if k.symbol != "" {
		crumbs = append(crumbs, chrome.Crumb{Label: k.symbol, Icon: icons.ListView, Menu: func(m *ui.Menu) { w.symbolCrumbMenu(m, g, tab) }})
	}
	if k.active && len(crumbs) > 0 {
		last := &crumbs[len(crumbs)-1]
		last.Open, last.Focus = w.crumbs.menu, w.crumbs.focus
	}
	ui.Row().Style(s.Width(s.Fill), s.NoShrink(true), s.Background(p.Layer.Editor), s.Overflow(s.Clip)).Children(func() {
		chrome.Breadcrumbs(breadcrumbLabel, crumbs).OnKey(func(ev ui.KeyEvent) bool {
			if ev.Key != ui.KeyEscape || ev.Mods != 0 {
				return false
			}
			w.focusTab.Set(tab)
			return true
		})
	})
}

func (w *Workspace) FocusBreadcrumbs(open bool) {
	if t := w.active.ActiveTab(); t != nil && onDisk(t.Path) {
		w.crumbs.menu.Set(open)
		w.crumbs.focus.Set(true)
	}
}

func (w *Workspace) crumbPath(file string) (names, paths []string) {
	anchor := string(filepath.Separator)
	home, err := os.UserHomeDir()
	switch {
	case fsutil.Within(w.Root, file):
		anchor = w.Root
	case err == nil && fsutil.Within(home, file):
		anchor = home
		names, paths = []string{fsutil.HomePrefix}, []string{home}
	}
	rel, _ := filepath.Rel(anchor, file)
	parts := strings.Split(rel, string(filepath.Separator))
	for i, part := range parts {
		names = append(names, part)
		paths = append(paths, filepath.Join(anchor, filepath.Join(parts[:i+1]...)))
	}
	return names, paths
}

func (w *Workspace) folderCrumbMenu(m *ui.Menu, dir string) {
	entries, err := os.ReadDir(dir)
	if err != nil {
		m.Item(err.Error()).Disabled(true)
		return
	}
	for _, e := range entries[:min(len(entries), maxCrumbEntries)] {
		p := filepath.Join(dir, e.Name())
		if w.excluded(p) {
			continue
		}
		m.Item(e.Name()).OnClick(func() {
			if e.IsDir() {
				w.revealPath(p, true)
			} else {
				w.OpenFile(p, false, true)
			}
		})
	}
}

func (w *Workspace) fileCrumbMenu(m *ui.Menu, g *layout.Group, tab *layout.Tab) {
	m.Item("Reveal in Explorer View").Disabled(!fsutil.Within(w.Root, tab.Path)).OnClick(func() {
		w.activate(g, tab)
		w.revealPath(tab.Path, false)
	})
	m.Item("Reveal in Finder").OnClick(func() {
		w.revealInFinder(tab.Path)
	})
	m.Separator()
	w.pathItems(m, tab.Path)
}

func (w *Workspace) symbolCrumbMenu(m *ui.Menu, g *layout.Group, tab *layout.Tab) {
	e := w.symbols[tab.Path]
	if e == nil {
		return
	}
	for _, s := range e.syms[:min(len(e.syms), maxCrumbEntries)] {
		m.Item(s.Name).OnClick(func() {
			w.activate(g, tab)
			w.goToLocation(g, session.Location{Path: tab.Path, Line: s.Line, Col: s.Col})
		})
	}
}

func (w *Workspace) revealPath(p string, dir bool) {
	if !fsutil.Within(w.Root, p) {
		w.revealInFinder(p)
		return
	}
	w.ShowSideView(ExplorerView)
	w.expandExplorer()
	if dir {
		w.tree.Expand(p)
	} else {
		w.tree.Reveal(p)
	}
	w.tree.Focus()
}

func (w *Workspace) symbolLanguage(tab *layout.Tab) (string, bool) {
	st := tab.Editor
	if st == nil || st.Buffer == nil || st.Buffer.Language() == nil {
		return "", false
	}
	buf := st.Buffer
	lang := buf.Language().Name
	return lang, symbols.Supports(lang) && buf.Len() <= problems.MaxTextSize
}

func (w *Workspace) scanSymbols(tab *layout.Tab) {
	lang, ok := w.symbolLanguage(tab)
	if !ok {
		return
	}
	buf := tab.Editor.Buffer
	e := w.symbols[tab.Path]
	if e == nil {
		e = &symbolEntry{}
		w.symbols[tab.Path] = e
	}
	version := buf.Version()
	if e.running || e.syms != nil && e.version == version {
		return
	}
	e.running = true
	text := buf.String()
	applog.Go(func() {
		syms := symbols.Scan(lang, text)
		if syms == nil {
			syms = []symbols.Symbol{}
		}
		w.updateQuietly(func() bool {
			changed := !slices.Equal(e.syms, syms)
			e.running, e.version, e.syms = false, version, syms
			return changed
		})
	})
}

func (w *Workspace) symbolName(tab *layout.Tab) string {
	if _, ok := w.symbolLanguage(tab); !ok {
		return ""
	}
	e := w.symbols[tab.Path]
	if e == nil {
		return ""
	}
	line := tab.Editor.CursorPos().Line
	name := ""
	for _, sym := range e.syms {
		if sym.Line > line {
			break
		}
		name = sym.Name
	}
	return name
}
