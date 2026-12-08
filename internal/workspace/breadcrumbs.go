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
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	breadcrumbLabel = "Breadcrumbs"
	maxCrumbEntries = 200
)

type crumbFocus struct {
	want, open, menu bool
}

type symbolEntry struct {
	version uint64
	running bool
	syms    []symbols.Symbol
}

func (w *Workspace) breadcrumbs(g *layout.Group, tab *layout.Tab) {
	if !onDisk(tab.Path) {
		return
	}
	segments, dirs := w.crumbPath(tab.Path)
	crumbs := make([]chrome.Crumb, 0, len(segments)+1)
	for i, seg := range segments {
		last := i == len(segments)-1
		p := dirs[i]
		cr := chrome.Crumb{Label: tablabel.LTR(seg), Leading: func() { icons.FileIcon(seg, !last, false, token.IconSize.Px()) }}
		if last {
			cr.Menu = func(m *ui.Menu) { w.fileCrumbMenu(m, g, tab) }
		} else {
			cr.Menu = func(m *ui.Menu) { w.folderCrumbMenu(m, p) }
		}
		crumbs = append(crumbs, cr)
	}
	if sym := w.symbolAt(tab); sym != "" {
		crumbs = append(crumbs, chrome.Crumb{Label: sym, Icon: icons.ListView, Menu: func(m *ui.Menu) { w.symbolCrumbMenu(m, g, tab) }})
	}
	if g == w.active && len(crumbs) > 0 {
		last := &crumbs[len(crumbs)-1]
		last.Open, last.Focus = &w.crumbs.menu, w.crumbs.want
		if w.crumbs.want && w.crumbs.open {
			w.crumbs.menu = true
		}
		w.crumbs.want, w.crumbs.open = false, false
	}
	// TODO(mygo 1.0): .Background(token.Of().Layer.Editor) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Background(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	ui.Row().Style(style.Width(style.Fill), style.NoShrink(true), style.Background(token.Of().Layer.Editor), style.Overflow(style.Clip)).Children(func() {
		if chrome.Breadcrumbs(breadcrumbLabel, crumbs).Shortcut(0, ui.KeyEscape) {
			w.focusTab = tab
		}
	})
}

func (w *Workspace) FocusBreadcrumbs(open bool) {
	if t := w.active.ActiveTab(); t != nil && onDisk(t.Path) {
		w.crumbs = crumbFocus{want: true, open: open}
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
	w.tools.explorerCollapsed = false
	if dir {
		w.tree.Expand(p)
	} else {
		w.tree.Reveal(p)
	}
	w.tree.Focus()
}

func (w *Workspace) symbolAt(tab *layout.Tab) string {
	st := tab.Editor
	if st == nil || st.Buffer == nil || st.Buffer.Language() == nil {
		return ""
	}
	buf := st.Buffer
	lang := buf.Language().Name
	if !symbols.Supports(lang) || buf.Len() > problems.MaxTextSize {
		return ""
	}
	e := w.symbols[tab.Path]
	if e == nil {
		e = &symbolEntry{}
		w.symbols[tab.Path] = e
	}
	if version := buf.Version(); !e.running && (e.syms == nil || e.version != version) {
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
	line := st.CursorPos().Line
	name := ""
	for _, s := range e.syms {
		if s.Line > line {
			break
		}
		name = s.Name
	}
	return name
}
