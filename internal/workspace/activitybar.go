package workspace

import (
	"maps"
	"slices"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/chrome"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	searchActivityLabel   = "Search"
	searchActivityCommand = "workbench.action.findInFiles"
	activityLabel         = "Activity Bar"
	manageLabel           = "Manage"
)

func (w *Workspace) visibleViews() []toolView {
	hidden := w.tools.hiddenViews.Get()
	return slices.DeleteFunc(slices.Clone(w.tools.sideViews), func(v toolView) bool { return hidden[v.id] })
}

type activityEntry struct {
	item chrome.Activity
	view string
}

func (w *Workspace) activityEntries() (entries []activityEntry, selected int) {
	w.activity.Get()
	views := w.visibleViews()
	searching := w.searchTextShown()
	side := w.tools.side.Get()
	for _, v := range views {
		item := chrome.Activity{Icon: v.icon, Label: v.title, Keys: w.keyLabel(v.command)}
		if v.badge != nil {
			item.Badge = v.badge()
			if v.badgeTip != nil && item.Badge > 0 {
				item.BadgeTip = v.badgeTip(item.Badge)
			}
		}
		if v.id == side && !searching {
			selected = len(entries)
		}
		entries = append(entries, activityEntry{item: item, view: v.id})
		if v.id == ExplorerView {
			entries = append(entries, w.searchEntry())
		}
	}
	if !slices.ContainsFunc(entries, func(e activityEntry) bool { return e.view == "" }) {
		entries = slices.Insert(entries, 0, w.searchEntry())
		selected++
	}
	if searching {
		selected = slices.IndexFunc(entries, func(e activityEntry) bool { return e.view == "" })
	}
	return entries, selected
}

func (w *Workspace) searchEntry() activityEntry {
	return activityEntry{item: chrome.Activity{Icon: icons.Search, Label: searchActivityLabel, Keys: w.keyLabel(searchActivityCommand)}}
}

func (w *Workspace) activityBar(showActions func() bool) {
	p := token.Of()
	selected := ui.NewSignal(0)
	ui.Watch(func() int {
		_, i := w.activityEntries()
		return i
	}, func(i, _ int) { selected.Set(i) })
	row := ui.Row().Style(s.Width(s.Fill), s.NoShrink(true), s.Align(s.Center), s.Padding(0, token.PadRow.Px(), 0, 0), s.BorderColor(p.Border.Section), s.BorderWidth(0, 0, token.BorderWidth.Px(), 0))
	row.Children(func() {
		bar := chrome.ActivityBar(activityLabel, selected, func() []chrome.Activity {
			entries, _ := w.activityEntries()
			items := make([]chrome.Activity, len(entries))
			for i, e := range entries {
				items[i] = e.item
			}
			return items
		}, func(i int) {
			entries, _ := w.activityEntries()
			if i < 0 || i >= len(entries) {
				return
			}
			if entries[i].view == "" {
				w.ShowSearch()
			} else {
				w.ShowSideView(entries[i].view)
			}
		}).Style(s.Shrink(1), s.MinWidth(0))
		w.takeFocus(partSide, bar)
		ui.Box().Style(s.Grow(1))
		ui.DynamicOn(w.tools.side.Get, func(id string) {
			v := findView(w.tools.sideViews, id)
			if v == nil || v.actions == nil {
				return
			}
			dim := s.Opacity(token.OpacityHidden.Value())
			action.Toolbar(v.title).Style(s.Dynamic(func() s.Attr {
				if showActions() {
					return s.Of()
				}
				return dim
			})).Children(v.actions)
		})
		action.MenuIconButton(icons.Settings, manageLabel, action.IconOptions{}, w.manageMenu)
	})
	row.ContextMenu(w.activityMenu)
}

func (w *Workspace) manageMenu(m *ui.Menu) {
	w.commandItem(m, "Command Palette...", "workbench.action.showCommands")
	m.Separator()
	w.commandItem(m, "Settings", "workbench.action.openSettings")
	w.commandItem(m, "Keyboard Shortcuts", "workbench.action.openGlobalKeybindings")
}

func (w *Workspace) activityMenu(m *ui.Menu) {
	hidden := w.tools.hiddenViews.Peek()
	visible := len(w.visibleViews())
	for _, v := range w.tools.sideViews {
		shown := !hidden[v.id]
		m.Item(v.title).Checked(shown).Disabled(shown && visible == 1).OnClick(func() {
			w.setViewHidden(v.id, shown)
		})
	}
}

func (w *Workspace) setViewHidden(id string, hidden bool) {
	next := maps.Clone(w.tools.hiddenViews.Peek())
	if next == nil {
		next = map[string]bool{}
	}
	next[id] = hidden
	w.tools.hiddenViews.Set(next)
	if !hidden || w.tools.side.Peek() != id {
		return
	}
	if views := w.visibleViews(); len(views) > 0 {
		w.tools.side.Set(views[0].id)
	}
}
