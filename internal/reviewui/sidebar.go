package reviewui

import (
	"slices"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/review"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	sidebarTitle       = "Annotations"
	globalTitle        = "Global comments"
	addGlobalLabel     = "Add Global Comment"
	globalComposer     = "Global Comment"
	sidebarHint        = "Click a line number, or the + beside it, to leave feedback on a line."
	annotationsCountOf = "annotations"
)

func (t *Tab) sidebar() {
	p := token.Of()
	ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill), s.Background(p.Layer.SideBar)).Role(ui.RoleRegion).Label(sidebarTitle).Children(func() {
		ui.Row().Style(s.Width(s.Fill), s.Height(token.ToolbarHeight.Px()), s.NoShrink(true), s.Padding(0, token.PadPanel.Px()), s.Gap(token.GapInline.Px()), s.Align(s.Center), s.BorderColor(p.Border.Default), s.BorderWidth(0, 0, token.BorderWidth.Px(), 0)).Children(func() {
			design.Text(sidebarTitle, token.TextStrong).Role(ui.RoleHeading).Level(2)
			ui.DynamicOn(t.noteCount, func(n int) { badge.Count(n, badge.CountOptions{Label: annotationsCountOf}) })
		})
		ui.ScrollView().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
			ui.Column().Style(s.Width(s.Fill), s.Padding(token.PadPanel.Px()), s.Gap(token.GapGroup.Px())).Children(func() {
				t.globalSection()
				t.fileSections()
				ui.Show(t.showsHint, func() { design.Text(sidebarHint, token.TextParagraph).Style(s.Wrap(true)) })
			})
		})
	})
}

func (t *Tab) noteCount() int { return len(t.notes.Get()) }

func (t *Tab) showsHint() bool { return t.noteCount() == 0 && !t.inline.open() }

func noteID(n note) int { return n.id }

func (t *Tab) panelOpenFor(scope review.Scope, path string) bool {
	d := t.panel.draft.Get()
	return d.open && d.ann.Scope == scope && (scope == review.ScopeGeneral || d.ann.Path == path)
}

func (t *Tab) editingPanel(id int) bool {
	d := t.panel.draft.Get()
	return d.open && d.editing == id
}

func (t *Tab) globalNotes() []note {
	var out []note
	for _, n := range t.notes.Get() {
		if n.Scope == review.ScopeGeneral && !t.editingPanel(n.id) {
			out = append(out, n)
		}
	}
	return out
}

func (t *Tab) globalSection() {
	globals := ui.NewMemoFunc(t.globalNotes, slices.Equal)
	ui.Column().Key("global").Style(s.Width(s.Fill), s.Gap(token.GapInline.Px())).Children(func() {
		design.Text(globalTitle, token.TextTitle).Role(ui.RoleHeading).Level(3)
		ui.For(globals, noteID, func(n note) { t.card(n, true) })
		ui.Show(func() bool { return t.panelOpenFor(review.ScopeGeneral, "") }, func() {
			t.composer(t.panel, func() string { return globalComposer })
		}, func() {
			add, _ := action.Lookup(AddGlobalCommentID)
			action.Button(addGlobalLabel, action.ButtonOptions{Icon: icons.Plus, Small: true, Keys: add.Keys, ID: AddGlobalCommentID}).OnClick(t.AddGlobalComment)
		})
	})
}

func (t *Tab) notedPaths() []string {
	var paths []string
	add := func(path string) {
		if !slices.Contains(paths, path) {
			paths = append(paths, path)
		}
	}
	for _, n := range t.notes.Get() {
		if n.Scope != review.ScopeGeneral {
			add(n.Path)
		}
	}
	if d := t.panel.draft.Get(); d.open && d.ann.Scope == review.ScopeFile {
		add(d.ann.Path)
	}
	return paths
}

func (t *Tab) fileNotes(path string) []note {
	var out []note
	notes := t.notes.Get()
	for _, scope := range []review.Scope{review.ScopeFile, review.ScopeLine} {
		for _, n := range notes {
			if n.Path == path && n.Scope == scope && !t.editingPanel(n.id) {
				out = append(out, n)
			}
		}
	}
	return out
}

func (t *Tab) fileSections() {
	paths := ui.NewMemoFunc(t.notedPaths, slices.Equal)
	ui.For(paths, func(path string) string { return path }, t.fileSection)
}

func (t *Tab) fileSection(path string) {
	notes := ui.NewMemoFunc(func() []note { return t.fileNotes(path) }, slices.Equal)
	ui.Column().Key("file:"+path).Style(s.Width(s.Fill), s.Gap(token.GapInline.Px())).Children(func() {
		design.Text(path, token.TextStrong).Style(s.SingleLine(true)).Role(ui.RoleHeading).Level(3)
		ui.For(notes, noteID, func(n note) { t.card(n, true) })
		ui.Show(func() bool { return t.panelOpenFor(review.ScopeFile, path) }, func() {
			t.composer(t.panel, func() string { return fileCommentLabel })
		})
	})
}
