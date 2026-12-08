package reviewui

import (
	"fmt"
	"slices"
	"strings"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git/diffmode"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/multidiff"
	"github.com/ZerGo0/editor/internal/review"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	commentLabel       = "Comment"
	suggestionLabel    = "Suggested Code"
	addSuggestionLabel = "Add Suggested Code"
	commentPlaceholder = "Leave feedback..."
	addCommentLabel    = "Add Comment"
	saveCommentLabel   = "Save Comment"
	cancelLabel        = "Cancel"
	editLabel          = "Edit Annotation"
	deleteLabel        = "Delete Annotation"
	fileCommentLabel   = "File Comment"
	selectionComment   = "Comment"
	selectionTooltip   = "Comment on Selection"
	revealTooltip      = "Show in Diff"
	submitKeys         = "\u2318\u21a9"
	cancelKeys         = "Esc"
	composerMinLines   = 2
	composerMaxLines   = 10
	estimatedRows      = 4
)

type note struct {
	id int
	review.Annotation
}

type noteKey struct{ id int }

type draftKey struct{}

type draft struct {
	open    bool
	editing int
	ann     review.Annotation
	suggest bool
}

type composerState struct {
	draft      *ui.Signal[draft]
	text       *ui.Signal[string]
	suggestion *ui.Signal[string]
}

func newComposerState() *composerState {
	return &composerState{draft: ui.NewSignal(draft{}), text: ui.NewSignal(""), suggestion: ui.NewSignal("")}
}

func (c *composerState) open() bool { return c.draft.Get().open }

func (c *composerState) start(d draft, text, suggestion string) {
	c.draft.Set(d)
	c.text.Set(text)
	c.suggestion.Set(suggestion)
}

func (c *composerState) reset() { c.start(draft{}, "", "") }

func (c *composerState) empty() bool {
	return strings.TrimSpace(c.text.Get()) == "" && (!c.draft.Get().suggest || strings.TrimSpace(c.suggestion.Get()) == "")
}

func (c *composerState) suggesting() bool { return c.draft.Get().suggest }

func (c *composerState) suggestible() bool { return c.draft.Get().ann.Scope == review.ScopeLine }

func (c *composerState) editing() bool { return c.draft.Get().editing != 0 }

func (c *composerState) addSuggestion() {
	d := c.draft.Peek()
	d.suggest = true
	c.draft.Set(d)
	c.suggestion.Set(d.ann.Quote)
}

func (t *Tab) annotations() []review.Annotation {
	notes := t.notes.Peek()
	out := make([]review.Annotation, len(notes))
	for i, n := range notes {
		out[i] = n.Annotation
	}
	return out
}

func (t *Tab) save(c *composerState) {
	if c.empty() {
		return
	}
	d := c.draft.Peek()
	a := d.ann
	a.Text, a.Suggestion = strings.TrimSpace(c.text.Peek()), ""
	if suggestion := c.suggestion.Peek(); d.suggest && strings.TrimSpace(suggestion) != "" {
		a.Suggestion = strings.TrimRight(suggestion, "\n")
	}
	notes := slices.Clone(t.notes.Peek())
	if d.editing != 0 {
		for i := range notes {
			if notes[i].id == d.editing {
				notes[i].Annotation = a
			}
		}
	} else {
		t.nextID++
		notes = append(notes, note{id: t.nextID, Annotation: a})
	}
	t.notes.Set(notes)
	c.reset()
	t.clearSelection(a.Path)
}

func (t *Tab) remove(id int) {
	notes := t.notes.Peek()
	for i, n := range notes {
		if n.id == id {
			t.notes.Set(append(notes[:i:i], notes[i+1:]...))
			delete(t.heights, noteKey{id})
			return
		}
	}
}

func (t *Tab) edit(n note) {
	d := draft{open: true, editing: n.id, ann: n.Annotation, suggest: n.Suggestion != ""}
	if n.Scope == review.ScopeLine {
		t.inline.start(d, n.Text, n.Suggestion)
		t.reveal(n.Annotation)
		return
	}
	t.panel.start(d, n.Text, n.Suggestion)
}

func (t *Tab) compose(path string, d *editor.DiffState, r editor.DiffLineRange) {
	if t.done.Peek() {
		return
	}
	buf, side := d.New, review.SideNew
	if r.Side == editor.DiffOld {
		buf, side = d.Old, review.SideOld
	}
	if buf == nil {
		return
	}
	a := review.Annotation{Scope: review.ScopeLine, Path: path, Side: side, Start: r.Start + 1, End: r.End + 1, Quote: quote(buf, r.Start, r.End)}
	if cur := t.inline.draft.Peek(); cur.open && cur.editing == 0 {
		cur.ann = a
		t.inline.draft.Set(cur)
		return
	}
	t.inline.start(draft{open: true, ann: a}, "", "")
}

func (t *Tab) composeSelection(path string, d *editor.DiffState, s multidiff.TextSelection) {
	buf := d.New
	if s.Side == editor.DiffOld {
		buf = d.Old
	}
	if buf == nil || s.End > buf.Len() {
		return
	}
	first, last := buf.Pos(s.Start), buf.Pos(s.End)
	end := last.Line
	if end > first.Line && last.Col == 0 {
		end--
	}
	r := editor.DiffLineRange{Side: s.Side, Start: first.Line, End: end}
	t.compose(path, d, r)
	if cur := t.inline.draft.Peek(); cur.open && cur.ann.Path == path {
		cur.ann.Quote = buf.Slice(s.Start, s.End)
		t.inline.draft.Set(cur)
		d.SetSelectedLines(r, true)
	}
}

func quote(buf *editor.Buffer, start, end int) string {
	lines := make([]string, 0, end-start+1)
	for i := start; i <= end && i < buf.LineCount(); i++ {
		lines = append(lines, strings.TrimRight(buf.Line(i), "\r\n"))
	}
	return strings.Join(lines, "\n")
}

func (t *Tab) decorate(entries []multidiff.Entry) []multidiff.Entry {
	for i := range entries {
		e := &entries[i]
		if e.Section != nil || e.Path == "" {
			continue
		}
		path, setup, rows, actions := e.Path, e.Setup, e.Annotations, e.Actions
		e.Setup = func(d *editor.DiffState, eng *diffmode.Engine) {
			if setup != nil {
				setup(d, eng)
			}
			t.states[path] = d
			d.LineSelection = true
			d.OnLineSelection = func(r editor.DiffLineRange) { t.compose(path, d, r) }
			d.OnGutterButton = func(r editor.DiffLineRange) { t.compose(path, d, r) }
			eng.Install(func(a editor.DiffAnnotation) { t.row(a) })
		}
		e.SelectionActions = func(d *editor.DiffState, s multidiff.TextSelection, done func()) {
			opts := action.ButtonOptions{Icon: icons.Comment, Small: true, Tooltip: selectionTooltip, Disabled: t.done.Get, ID: "comment-selection"}
			action.Button(selectionComment, opts).OnClick(func() {
				t.composeSelection(path, d, s)
				done()
			})
		}
		e.Annotations = func(d *editor.DiffState) []editor.DiffAnnotation {
			var base []editor.DiffAnnotation
			if rows != nil {
				base = rows(d)
			}
			return append(base, t.rows(path, d)...)
		}
		e.Actions = func() {
			action.IconButton(icons.Comment, fileCommentLabel, action.IconOptions{Disabled: t.done.Get, ID: "file-comment"}).OnClick(func() {
				t.panel.start(draft{open: true, ann: review.Annotation{Scope: review.ScopeFile, Path: path}}, "", "")
			})
			if actions != nil {
				actions()
			}
		}
	}
	return entries
}

func (t *Tab) rows(path string, d *editor.DiffState) []editor.DiffAnnotation {
	t.measured.Get()
	notes, inline := t.notes.Get(), t.inline.draft.Get()
	var out []editor.DiffAnnotation
	add := func(a review.Annotation, key any) {
		side, buf := editor.DiffNew, d.New
		if a.Side == review.SideOld {
			side, buf = editor.DiffOld, d.Old
		}
		line := a.End - 1
		if buf != nil {
			line = min(line, buf.LineCount()-1)
		}
		out = append(out, editor.DiffAnnotation{Side: side, Line: max(line, 0), Height: t.height(key), Key: key})
	}
	for _, n := range notes {
		if n.Scope == review.ScopeLine && n.Path == path && !(inline.open && inline.editing == n.id) {
			add(n.Annotation, noteKey{n.id})
		}
	}
	if inline.open && inline.ann.Path == path {
		add(inline.ann, draftKey{})
	}
	return out
}

func (t *Tab) height(key any) float32 {
	if h, ok := t.heights[key]; ok {
		return h
	}
	return token.ControlHeight.Px() * estimatedRows
}

func (t *Tab) row(a editor.DiffAnnotation) {
	ui.Column().Style(style.Width(style.Fill), style.Height(style.Fill), style.Overflow(style.ClipY)).Children(func() {
		body := ui.Column().Key(fmt.Sprint(a.Key)).Style(style.Width(style.Fill), style.Padding(token.GapTight.Px(), token.PadPanel.Px()))
		body.Children(func() {
			switch k := a.Key.(type) {
			case draftKey:
				t.composer(t.inline, t.inlineTitle)
			case noteKey:
				ui.DynamicOn(func() note { return t.find(k.id) }, func(n note) {
					if n.id != 0 {
						t.card(n, false)
					}
				})
			}
		})
		size := body.Size()
		ui.Watch(func() float32 { return size.Get().Height }, func(h, _ float32) {
			if h > 0 && h != t.heights[a.Key] {
				t.heights[a.Key] = h
				t.measured.Set(t.measured.Peek() + 1)
			}
		})
	})
}

func (t *Tab) find(id int) note {
	for _, n := range t.notes.Get() {
		if n.id == id {
			return n
		}
	}
	return note{}
}

func (t *Tab) inlineTitle() string {
	a := t.inline.draft.Get().ann
	return review.LineLabel(a.Start, a.End)
}

func (t *Tab) composer(c *composerState, title func() string) {
	p := token.Of()
	submit := func() { t.save(c) }
	ui.Column().Key("composer").Style(style.Width(style.Fill), style.Gap(token.GapInline.Px()), style.Padding(token.GapControl.Px(), token.PadPanel.Px()), style.Background(p.Layer.Widget), style.BorderWidth(token.BorderWidth.Px()), style.BorderColor(p.Accent.Focus), style.Radius(token.RadiusCard.Px())).
		Role(ui.RoleGroup).Label(title).OnShortcut(ui.Cmd, ui.KeyEnter, submit).OnShortcut(0, ui.KeyEscape, c.reset).Children(func() {
		design.Text(title, token.TextStrong)
		field.TextArea(commentLabel, c.text, field.AreaOptions{Placeholder: commentPlaceholder, MinLines: composerMinLines, MaxLines: composerMaxLines, AutoFocus: true, ID: "comment"})
		ui.Show(c.suggesting, func() {
			field.TextArea(suggestionLabel, c.suggestion, field.AreaOptions{MinLines: composerMinLines, MaxLines: composerMaxLines, Mono: true, ID: "suggestion"})
		}, func() {
			ui.Show(c.suggestible, func() {
				action.Button(addSuggestionLabel, action.ButtonOptions{Variant: action.Ghost, Small: true, Icon: icons.Plus, ID: "add-suggestion"}).OnClick(c.addSuggestion)
			})
		})
		ui.Row().Style(style.Width(style.Fill), style.Justify(style.End), style.Gap(token.GapControl.Px())).Children(func() {
			action.Button(cancelLabel, action.ButtonOptions{Small: true, Keys: cancelKeys, ID: "cancel"}).OnClick(c.reset)
			ui.DynamicOn(c.editing, func(editing bool) {
				label := addCommentLabel
				if editing {
					label = saveCommentLabel
				}
				action.Button(label, action.ButtonOptions{Variant: action.Primary, Small: true, Keys: submitKeys, Disabled: c.empty, ID: "submit"}).OnClick(submit)
			})
		})
	})
}

func (t *Tab) card(n note, located bool) {
	p := token.Of()
	ui.Column().Key(n.id).Style(style.Width(style.Fill), style.Gap(token.GapInline.Px()), style.Padding(token.GapControl.Px(), token.PadPanel.Px()), style.Background(p.Layer.Panel), style.BorderWidth(token.BorderWidth.Px()), style.BorderColor(p.Border.Default), style.Radius(token.RadiusCard.Px())).
		Role(ui.RoleGroup).Label(n.Short() + " " + n.Text).Children(func() {
		ui.Row().Style(style.Width(style.Fill), style.Align(style.Center), style.Gap(token.GapTight.Px())).Children(func() {
			if located && n.Scope == review.ScopeLine {
				action.Button(n.Short(), action.ButtonOptions{Variant: action.Ghost, Small: true, Tooltip: revealTooltip, ID: "reveal"}).OnClick(func() { t.reveal(n.Annotation) })
			} else {
				design.Text(n.Short(), token.TextStrong)
			}
			design.Spacer()
			action.IconButton(icons.Edit, editLabel, action.IconOptions{Disabled: t.done.Get, ID: "edit"}).OnClick(func() { t.edit(n) })
			action.IconButton(icons.Close, deleteLabel, action.IconOptions{Disabled: t.done.Get, ID: "delete"}).OnClick(func() { t.remove(n.id) })
		})
		if n.Text != "" {
			design.Text(n.Text, token.TextBody).Style(style.Wrap(true)).Selectable()
		}
		if n.Suggestion != "" {
			design.Text(n.Suggestion, token.TextMono).Style(style.Wrap(true), style.Width(style.Fill), style.Background(p.Layer.Input),
				style.Radius(token.RadiusControl.Px()), style.Padding(token.PadInputY.Px(), token.PadInputX.Px())).Selectable()
		}
	})
}

func (t *Tab) reveal(a review.Annotation) {
	if t.src == nil {
		return
	}
	t.src.View().RevealPath(a.Path)
	if d := t.states[a.Path]; d != nil && a.Scope == review.ScopeLine {
		side := editor.DiffNew
		if a.Side == review.SideOld {
			side = editor.DiffOld
		}
		d.SetSelectedLines(editor.DiffLineRange{Side: side, Start: a.Start - 1, End: a.End - 1}, true)
	}
}

func (t *Tab) clearSelection(path string) {
	if d := t.states[path]; d != nil {
		d.SetSelectedLines(editor.DiffLineRange{}, false)
	}
}
