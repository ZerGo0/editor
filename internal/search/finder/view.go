package finder

import (
	"errors"
	"slices"
	"strconv"
	"strings"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/picker"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
)

const (
	scopeLabel            = "Search scope"
	resultsLabel          = "Results"
	previewLabel          = "Preview"
	filterLabel           = "Filter"
	findWindowLabel       = "Open in Find Window"
	allTypesLabel         = "All File Types"
	nonProjectLabel       = "Include Non-Project Items"
	searchingText         = "Searching..."
	noMatchingResults     = "No matching results"
	placeholderAsideWords = 2
	placeholderLineWords  = 3
	pageRows              = token.SearchPopupRows - 1
	labelEverywhere       = "Search Everywhere"
	labelActions          = "Command Palette"
	labelFiles            = "Go to File"
	labelText             = "Find in Files"
	labelSymbols          = "Go to Symbol in Workspace"
	labelEditorSyms       = "Go to Symbol in Editor"
	labelLine             = "Go to Line/Column"
	labelHelp             = "Help"
	placeholderAll        = "Search files, actions and text"
	placeholderActs       = "Type the name of a command to run"
	placeholderFiles      = "Search files by name (type ? for help)"
	placeholderText       = "Type the text to search for"
)

var pickerTabs = [tabCount]picker.Tab{
	{Title: tabTitles[TabAll], Command: "workbench.action.searchEverywhere"},
	{Title: tabTitles[TabActions], Command: "workbench.action.showCommands"},
	{Title: tabTitles[TabFiles], Command: "workbench.action.quickOpen"},
	{Title: tabTitles[TabText], Command: "workbench.action.findInFiles"},
}

func (d *Dialog) label() string {
	switch d.Tab() {
	case TabActions:
		return labelActions
	case TabText:
		if d.st.showReplace.Get() {
			return titleReplace
		}
		return labelText
	case TabFiles:
		q := strings.TrimLeft(d.st.query.Get(), " ")
		switch {
		case strings.HasPrefix(q, prefixSymbols):
			return labelSymbols
		case strings.HasPrefix(q, prefixEditorSymbols):
			return labelEditorSyms
		case strings.HasPrefix(q, prefixLine):
			return labelLine
		case strings.HasPrefix(q, prefixHelp):
			return labelHelp
		}
		return labelFiles
	}
	return labelEverywhere
}

func placeholder(tab Tab) string {
	return [tabCount]string{placeholderAll, placeholderActs, placeholderFiles, placeholderText}[tab]
}

func (d *Dialog) queryError() string {
	if d.wantsText() {
		return d.text.live().err
	}
	return ""
}

func (d *Dialog) busy() bool {
	return d.loading.Get() || d.text.live().searching || d.replacing.Get()
}

func (d *Dialog) barBusy() bool {
	return d.showBusy.Get() && (d.loading.Get() || d.replacing.Get() || d.Tab() != TabAll && d.text.live().searching)
}

func (d *Dialog) View() {
	ui.Show(d.open.Get, d.mount)
}

func (d *Dialog) mount() {
	d.pal = token.Of()
	d.watchBusy()
	ui.Watch(d.inputs, d.inputsChanged)
	ui.Watch(d.text.rev.Get, func(int, int) {
		if d.text.version != d.shown && !d.rowsFull() {
			d.compose(d.text.takeRenewed())
		}
	})
	picker.Dialog(d.label, picker.DialogOptions{Layout: d.st.layout, WindowKeys: d.env.WindowKeys, Shortcuts: d.shortcuts(), OnClose: d.dismiss}, d.body)
	ui.Show(d.confirm.Get, d.confirmView)
}

func (d *Dialog) dismiss() {
	if !d.confirm.Peek() {
		d.Close()
	}
}

func (d *Dialog) onTextTab() bool {
	return d.Tab() == TabText
}

func (d *Dialog) previewShown() bool {
	return d.st.preview.Get() && d.hasPreview()
}

func (d *Dialog) hasPreview() bool {
	tab := d.Tab()
	return tab == TabFiles || tab == TabText
}

func (d *Dialog) previewable(row int) bool {
	if row < 0 || row >= len(d.rowEntry) || d.rowEntry[row] == noEntry {
		return false
	}
	kind := d.entries[d.rowEntry[row]].kind
	return kind != kindMore && kind != kindHint
}

func (d *Dialog) body() {
	picker.Grip(d.st.layout, picker.Header(func() { picker.Tabs(scopeLabel, d.tab, pickerTabs[:]) }, d.headerActions))
	d.queryRow()
	ui.Show(d.onTextTab, d.optionsRow)
	ui.Show(d.noRows, d.emptyState)
	picker.Results(d.results, picker.ResultsOptions{Label: resultsLabel, Fill: true, Input: d.field.Get, Busy: d.busy,
		OnSelect: d.selectRow, OnAccept: d.acceptRow})
	ui.Show(d.previewShown, d.previewPane)
}

func (d *Dialog) selectRow(row int) {
	d.moved = true
	if !d.previewShown() || !d.previewable(row) {
		d.accept(row, false)
	}
}

func (d *Dialog) acceptRow(row int) {
	if d.loading.Peek() {
		d.acceptSelected(false)
		return
	}
	d.moved = true
	d.accept(row, false)
}

func (d *Dialog) acceptSelected(side bool) {
	if d.loading.Peek() {
		d.deferred = deferredAccept{on: true, side: side}
		return
	}
	d.accept(d.results.Selected.Peek(), side)
}

type previewAt struct {
	row, rows int
	busy      bool
}

func (d *Dialog) previewPane() {
	ui.Watch(func() previewAt {
		return previewAt{row: d.results.Selected.Get(), rows: d.composed.Get(), busy: d.busy()}
	}, func(previewAt, previewAt) { d.syncPreview() })
	d.preview.pane(d.st.layout, d.results)
}

func (d *Dialog) handleKeys(k picker.Keys) {
	switch {
	case k.Next:
		d.cycleTab(1)
	case k.Previous:
		d.cycleTab(-1)
	case k.Down:
		d.move(1)
	case k.Up:
		d.move(-1)
	case k.PageDown:
		d.move(pageRows)
	case k.PageUp:
		d.move(-pageRows)
	case k.Side:
		d.acceptSelected(true)
	case k.Submitted:
		d.acceptSelected(false)
	case k.Older:
		d.recall(d.st.history.Prev)
	case k.Newer:
		d.recall(d.st.history.Next)
	}
	if k.Changed {
		d.queryChanged()
	}
}

func (d *Dialog) recall(step func(string) (string, bool)) {
	if d.Tab() != TabText {
		return
	}
	if q, ok := step(d.st.query.Peek()); ok {
		d.st.query.Set(q)
		d.queryChanged()
	}
}

func (d *Dialog) move(delta int) {
	d.moved = true
	d.results.Move(delta)
}

func (d *Dialog) syncPreview() {
	e, ok := d.current()
	if !ok && d.busy() {
		return
	}
	if !ok {
		d.preview.show(Location{})
		return
	}
	loc, ok := e.location()
	if !ok {
		d.preview.show(Location{})
		return
	}
	d.preview.show(loc)
}

func (d *Dialog) filtered() bool {
	return len(d.st.fileTypes.Get()) > 0 || d.st.nonProject.Get()
}

func (d *Dialog) headerActions() {
	ui.Show(func() bool { return d.Tab() != TabActions }, func() {
		action.MenuIconButton(icons.Filter, filterLabel, action.IconOptions{Active: d.filtered}, d.filterMenu)
	})
	ui.Show(d.hasPreview, func() {
		action.ToggleIconButton(icons.Preview, previewLabel, d.st.preview, action.IconOptions{})
	})
	action.IconButton(icons.TreeView, findWindowLabel, action.IconOptions{Disabled: func() bool { return !d.canOpenInFind() }}).OnClick(d.openInFindWindow)
}

func (d *Dialog) filterMenu(m *ui.Menu) {
	types := d.st.fileTypes.Peek()
	action.Item(m, allTypesLabel, action.ItemOptions{Checked: len(types) == 0}).OnClick(func() { d.st.fileTypes.Set(nil) })
	for _, t := range d.fileTypes() {
		action.Item(m, t.name, action.ItemOptions{Checked: slices.Contains(types, t.name), Detail: strconv.Itoa(t.count)}).OnClick(func() { d.toggleFileType(t.name) })
	}
	m.Separator()
	nonProject := d.st.nonProject
	action.Item(m, nonProjectLabel, action.ItemOptions{Checked: nonProject.Peek()}).OnClick(func() { nonProject.Set(!nonProject.Peek()) })
}

type emptyShown struct {
	skeleton   bool
	title, err string
}

func (d *Dialog) noRows() bool {
	d.composed.Get()
	return len(d.rows) == 0
}

func (d *Dialog) emptyState() {
	settled := ""
	ui.DynamicOn(func() emptyShown {
		busy, showBusy, problem, q, hint := d.busy(), d.showBusy.Get(), d.queryError(), strings.TrimSpace(d.st.query.Get()), d.hint()
		switch {
		case busy && showBusy:
			return emptyShown{skeleton: true}
		case busy:
			return emptyShown{title: settled}
		case problem != "":
			settled = ""
			return emptyShown{err: problem}
		case q == "":
			settled = hint
		default:
			settled = noMatchingResults
		}
		return emptyShown{title: settled}
	}, func(v emptyShown) {
		switch {
		case v.skeleton:
			list.Skeleton(searchingText, list.SkeletonRows, func(i int) list.Item {
				name := feedback.Placeholder(i, 1)
				return list.Item{Label: name, Aside: feedback.Placeholder(i+1, placeholderAsideWords), Leading: icons.FileLeading(name, false, false)}
			})
		case v.err != "":
			feedback.Error("The pattern is not valid", errors.New(v.err), nil)
		case v.title != "":
			feedback.Empty(feedback.EmptyOptions{Icon: icons.Search, Title: v.title})
		}
	})
}

func (d *Dialog) hint() string {
	return [tabCount]string{"Type to search files, actions and text", "Type the name of a command", "Type a file name. Add :line to jump to a line", "Type to search the text of your files"}[d.Tab()]
}

func quote(s string) string { return strconv.Quote(s) }

type FindResults struct {
	Title string
	Files []*FileNode
	Total int
	Busy  bool
}
