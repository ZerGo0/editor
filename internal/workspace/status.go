package workspace

import (
	"fmt"
	"maps"
	"slices"
	"strconv"

	"github.com/ZerGo0/editor/internal/design/chrome"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/document"
	"github.com/ZerGo0/editor/internal/gotoline"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/plural"
	"github.com/ZerGo0/editor/internal/problems"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	largeFileText = "Large file mode"
	readOnlyText  = "Read-only"
	lockedTooltip = "You do not have permission to change this file"
	largeFileTip  = "This file is large, so it opens in a lighter editor without syntax highlighting."
	plainFileText = "Large file: no highlighting"
	plainFileTip  = "This file is large, so syntax highlighting is off."
	encodingTip   = "File Encoding"
	gotoLineID    = "workbench.action.gotoLine"
	problemsID    = "workbench.actions.view.problems"
	todoID        = "todo.show"

	positionFormat   = "Ln %s, Col %s"
	unknownLine      = "?"
	statusProblems   = "Problems"
	statusTODO       = "TODO"
	statusPosition   = "Cursor Position"
	statusIndent     = "Indentation"
	statusEncoding   = "Encoding"
	statusLineEnding = "End of Line"
	statusLanguage   = "Language"
)

var (
	lineEndingNames = map[string]string{"\n": "LF", "\r\n": "CRLF", "\r": "CR"}
	statusItems     = []string{statusProblems, statusTODO, statusPosition, statusIndent, statusEncoding, statusLineEnding, statusLanguage}
)

func unsupportedReason(e *docEntry) string {
	switch e.doc.Kind {
	case document.Binary:
		return "This file is binary."
	}
	return ""
}

type problemsKey struct {
	errors, warnings, infos int
	hidden                  bool
}

type todoStatusKey struct {
	count  int
	hidden bool
}

type editorStatusKey struct {
	tab              *layout.Tab
	large, locked    bool
	notUTF8, plain   bool
	position, indent string
	eol, language    string
	hidden           uint32
}

func (w *Workspace) statusBar() {
	p := token.Of()
	bar := ui.Row().Style(s.Height(token.StatusBarHeight.Px()+token.BorderWidth.Px()), s.Padding(0, token.PadInputX.Px()), s.NoShrink(true), s.Width(s.Fill), s.Align(s.Center), s.Background(p.Layer.StatusBar), s.BorderColor(p.Border.Default), s.BorderWidth(token.BorderWidth.Px(), 0, 0, 0)).
		Role(ui.RoleToolbar).Label("Status Bar")
	bar.ContextMenu(w.statusMenu)
	bar.Children(func() {
		ui.ScrollView().Style(s.Direction(s.Horizontal), s.Overflow(s.ScrollX), s.Grow(1), s.Shrink(1), s.MinWidth(0), s.Height(s.Fill)).Children(func() {
			ui.Row().Style(s.Height(s.Fill), s.Align(s.Center)).Children(func() {
				for _, fn := range w.statusLeft {
					fn()
				}
				ui.DynamicOn(w.problemsKeyOf, w.problemsStatus)
				ui.DynamicOn(w.todoKeyOf, w.todoStatus)
				ui.DynamicOn(w.chordHint, func(hint string) {
					if hint != "" {
						chrome.StatusItem(hint, chrome.StatusOptions{ID: "chord", Tooltip: hint})
					}
				})
			})
		})
		ui.ScrollView().Style(s.Direction(s.Horizontal), s.Overflow(s.ScrollX), s.Shrink(1), s.MinWidth(0), s.Height(s.Fill)).Children(func() {
			ui.Row().Style(s.Height(s.Fill), s.Align(s.Center)).Children(func() {
				w.gitBlameStatus()
				ui.DynamicOn(w.editorStatusOf, w.activeStatus)
				w.notificationsStatus()
			})
		})
	})
}

func (w *Workspace) statusMask() uint32 {
	hidden := w.statusHidden.Get()
	var mask uint32
	for i, name := range statusItems {
		if hidden[name] {
			mask |= 1 << i
		}
	}
	return mask
}

func statusIsHidden(mask uint32, name string) bool {
	return mask&(1<<slices.Index(statusItems, name)) != 0
}

func (w *Workspace) todoKeyOf() todoStatusKey {
	w.activity.Get()
	return todoStatusKey{count: w.todoCount(), hidden: w.statusHidden.Get()[statusTODO]}
}

func (w *Workspace) todoStatus(k todoStatusKey) {
	if k.hidden {
		return
	}
	chrome.StatusParts(plural.Count(k.count, "TODO comment", "TODO comments"), []chrome.StatusPart{{Icon: icons.Todo, Text: strconv.Itoa(k.count)}},
		chrome.StatusOptions{ID: "todo", Command: todoID, Tooltip: "Toggle TODO", OnClick: func() { w.togglePanel(TODOPanel) }})
}

func (w *Workspace) editorStatusOf() editorStatusKey {
	w.activity.Get()
	k := editorStatusKey{hidden: w.statusMask()}
	tab := w.active.ActiveTab()
	if large := w.largeOf(tab); large != nil {
		k.large = true
		large.Revision()
		p := large.Position()
		line, column := unknownLine, unknownLine
		if p.Numbered {
			line = strconv.FormatInt(p.Line, 10)
		}
		if p.Column > 0 {
			column = strconv.FormatInt(p.Column, 10)
		}
		k.position = fmt.Sprintf(positionFormat, line, column)
		return k
	}
	d := w.docOf(tab)
	if tab == nil || tab.Editor == nil {
		return k
	}
	st := tab.Editor
	pos := st.CursorPos()
	k.tab = tab
	k.position = fmt.Sprintf(positionFormat, strconv.Itoa(pos.Line+1), strconv.Itoa(gotoline.CharColumn(st.Buffer.Line(pos.Line), pos.Col)))
	if n := len(st.Selections()); n > 1 {
		k.position += fmt.Sprintf(" (%d selections)", n)
	}
	k.indent = indentLabel(effectiveIndent(st))
	k.eol = lineEndingNames[st.Buffer.LineEnding()]
	k.language = plainTextName
	if l := st.Buffer.Language(); l != nil {
		k.language = l.Name
	}
	if d != nil {
		k.locked, k.notUTF8, k.plain = d.Locked, d.NotUTF8, d.Kind == document.Plain
	}
	return k
}

func (w *Workspace) activeStatus(k editorStatusKey) {
	if k.large {
		w.positionStatus(k)
		chrome.StatusItem(largeFileText, chrome.StatusOptions{ID: "large", Tooltip: largeFileTip})
		return
	}
	if k.tab != nil {
		w.editorStatus(k)
	}
}

func (w *Workspace) statusMenu(m *ui.Menu) {
	hidden := w.statusHidden.Peek()
	for _, name := range statusItems {
		shown := !hidden[name]
		m.Item(name).Checked(shown).OnClick(func() {
			next := maps.Clone(w.statusHidden.Peek())
			if next == nil {
				next = map[string]bool{}
			}
			next[name] = shown
			w.statusHidden.Set(next)
		})
	}
}

func (w *Workspace) problemsKeyOf() problemsKey {
	w.activity.Get()
	counts := w.problemCounts()
	return problemsKey{errors: counts[problems.Error], warnings: counts[problems.Warning], infos: counts[problems.Info], hidden: w.statusHidden.Get()[statusProblems]}
}

func (w *Workspace) problemsStatus(k problemsKey) {
	if k.hidden {
		return
	}
	parts := []chrome.StatusPart{
		{Icon: icons.Error, Text: strconv.Itoa(k.errors), Tone: token.ToneError},
		{Icon: icons.Warning, Text: strconv.Itoa(k.warnings), Tone: token.ToneWarning},
	}
	if k.infos > 0 {
		parts = append(parts, chrome.StatusPart{Icon: icons.Info, Text: strconv.Itoa(k.infos), Tone: token.ToneInfo})
	}
	label := "Problems: " + plural.Count(k.errors, "error", "errors") + ", " + plural.Count(k.warnings, "warning", "warnings")
	chrome.StatusParts(label, parts, chrome.StatusOptions{ID: "problems", Command: problemsID, OnClick: w.toggleProblems,
		Tooltip: "Toggle Problems"})
}

func (w *Workspace) toggleProblems() {
	w.togglePanel(ProblemsPanel)
}

func (w *Workspace) togglePanel(id string) {
	if w.panelShows(id) {
		w.TogglePanel()
		return
	}
	w.ShowPanel(id)
}

func (w *Workspace) problemCounts() map[problems.Severity]int {
	out := map[problems.Severity]int{}
	for _, e := range w.insights.problems {
		for _, p := range e.items {
			out[p.Severity]++
		}
	}
	for _, g := range w.configProblems() {
		out[problems.Error] += len(g.Entries)
	}
	return out
}

func (w *Workspace) positionStatus(k editorStatusKey) {
	if !statusIsHidden(k.hidden, statusPosition) {
		chrome.StatusItem(k.position, chrome.StatusOptions{ID: "position", Command: gotoLineID, Tooltip: "Go to Line/Column"})
	}
}

func (w *Workspace) editorStatus(k editorStatusKey) {
	tab := k.tab
	w.positionStatus(k)
	if !statusIsHidden(k.hidden, statusIndent) {
		chrome.StatusItem(k.indent, chrome.StatusOptions{ID: "indent", Label: statusIndent + ": " + k.indent, Tooltip: "Select Indentation", Menu: func(m *ui.Menu) { w.indentMenu(m, tab) }})
	}
	if k.locked {
		chrome.StatusItem(readOnlyText, chrome.StatusOptions{ID: "read-only", Icon: icons.Lock, Tooltip: lockedTooltip})
	}
	if !statusIsHidden(k.hidden, statusEncoding) {
		text := "UTF-8"
		if k.notUTF8 {
			text = "Read-only (not UTF-8)"
		}
		chrome.StatusItem(text, chrome.StatusOptions{ID: "encoding", Tooltip: encodingTip})
	}
	if k.plain {
		chrome.StatusItem(plainFileText, chrome.StatusOptions{ID: "plain", Tooltip: plainFileTip})
	}
	if !statusIsHidden(k.hidden, statusLineEnding) {
		chrome.StatusItem(k.eol, chrome.StatusOptions{ID: "eol", Label: statusLineEnding + ": " + k.eol, Tooltip: "Select End of Line Sequence", Menu: func(m *ui.Menu) { w.lineEndingMenu(m, tab) }})
	}
	if !statusIsHidden(k.hidden, statusLanguage) {
		chrome.StatusItem(k.language, chrome.StatusOptions{ID: "language", Label: statusLanguage + ": " + k.language, Tooltip: "Select Language Mode", OnClick: w.ChangeLanguage})
	}
}
