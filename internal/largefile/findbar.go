package largefile

import (
	"context"
	"errors"
	"strings"
	"unicode/utf8"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/findwidget"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	findPrefill   = 256
	findLabel     = "Find"
	statusSearch  = "Searching..."
	statusNone    = "No matches"
	statusChanged = "The text changed; search again"
)

type finder struct {
	open      *ui.Signal[bool]
	matchCase *ui.Signal[bool]
	query     *ui.Signal[string]
	input     ui.Element
	status    string
	miss      findKey
	seq       uint64
	cancel    context.CancelFunc
}

type findKey struct {
	query     string
	matchCase bool
	version   uint64
}

type findResult struct {
	seq   uint64
	key   findKey
	start int64
	end   int64
	found bool
	err   error
}

func (s *State) openFind() {
	if a, b := s.selection(); a < b && b-a <= findPrefill {
		if text, err := s.Doc.Slice(a, b); err == nil && !strings.Contains(text, "\n") {
			s.find.query.Set(text)
		}
	}
	if s.find.open.Peek() && s.find.input.Valid() {
		s.find.input.Focus()
	}
	s.find.open.Set(true)
}

func (s *State) matchCase() *ui.Signal[bool] {
	if s.Find == nil {
		return s.find.matchCase
	}
	return s.Find.MatchCase
}

func (s *State) history() *findwidget.History {
	if s.Find == nil {
		return nil
	}
	return &s.Find.History
}

func (s *State) closeFind() {
	s.stopSearch()
	s.find.open.Set(false)
	s.find.status = ""
	s.find.miss = findKey{}
	s.area.Focus()
}

func (s *State) stopSearch() {
	if s.find.cancel != nil {
		s.find.cancel()
		s.find.cancel = nil
	}
}

func (s *State) findStep(k ui.KeyEvent) bool {
	if !s.find.open.Peek() {
		return false
	}
	backward, ok := s.Find.Step(k.Mods, k.Key)
	if ok {
		s.searchNow(backward)
	}
	return ok
}

func (s *State) searchNow(backward bool) {
	s.search(backward)
	s.changed()
}

func (s *State) findBar() {
	p := token.Of()
	ui.Row().Style(style.Gap(token.GapControl.Px()), style.Padding(token.GapInline.Px(), token.PadRow.Px()), style.Align(style.Start), style.NoShrink(true), style.Width(style.Fill), style.Background(p.Layer.Panel), style.BorderColor(p.Border.Default), style.BorderWidth(0, 0, token.BorderWidth.Px(), 0)).Role(ui.RoleSearch).Label(findLabel).Children(func() {
		on := s.matchCase()
		in := findwidget.Field(findLabel, s.find.query, findwidget.FieldOptions{Toggles: []field.Toggle{
			{Icon: icons.CaseSensitive, Label: "Match Case", Keys: "⌥⌘C", On: on},
		}, History: s.history(), AutoFocus: true, OnSubmit: func(submit findwidget.Submit) {
			switch submit {
			case findwidget.Enter:
				s.searchNow(false)
			case findwidget.ShiftEnter:
				s.searchNow(true)
			}
		}})
		in.SetTextSelection(0, utf8.RuneCountInString(s.find.query.Peek()))
		in.OnKey(func(k ui.KeyEvent) bool {
			if k.Mods != 0 || k.Key != ui.KeyEscape {
				return false
			}
			s.closeFind()
			s.changed()
			return true
		}).Ref(&s.find.input)
		mounted := false
		ui.Watch(on.Get, func(bool, bool) {
			if mounted && s.find.query.Peek() != "" {
				s.searchNow(false)
			}
			mounted = true
		})
		ui.Row().Style(style.Height(token.ControlHeight.Px()), style.Align(style.Center), style.Gap(token.GapTight.Px()), style.NoShrink(true)).Children(func() {
			findwidget.PreviousMatch.Render(s.noMatches).OnClick(func() { s.searchNow(true) })
			findwidget.NextMatch.Render(s.noMatches).OnClick(func() { s.searchNow(false) })
			findwidget.Close.Render(nil).OnClick(func() {
				s.closeFind()
				s.changed()
			})
		})
	})
}

func (s *State) noMatches() bool {
	s.revision().Get()
	query := s.find.query.Get()
	return query == "" || s.find.miss == findKey{query: query, matchCase: s.matchCase().Get(), version: s.Doc.Version()}
}

func (s *State) search(backward bool) {
	query := s.find.query.Peek()
	if query == "" {
		s.openFind()
		return
	}
	if h := s.history(); h != nil {
		h.Add(query)
	}
	// TECHDEBT: A newline in the query matches the caret line's ending only; accept both endings in the matcher if files mix them.
	if ending := s.lineEnding(); ending != "\n" {
		query = strings.ReplaceAll(query, "\n", ending)
	}
	s.stopSearch()
	ctx, cancel := context.WithCancel(context.Background())
	s.find.cancel = cancel
	s.find.seq++
	s.find.status = statusSearch
	a, b := s.selection()
	from := b
	if backward {
		from = a
	}
	doc, win, matchCase := s.Doc, s.win, s.matchCase().Peek()
	req := findResult{seq: s.find.seq, key: findKey{query: s.find.query.Peek(), matchCase: matchCase, version: doc.Version()}}
	applog.Go(func() {
		r := req
		r.start, r.end, r.found, r.err = doc.Find(ctx, from, query, matchCase, backward)
		if r.err == nil && !r.found {
			wrap := int64(0)
			if backward {
				wrap = doc.Len()
			}
			r.start, r.end, r.found, r.err = doc.Find(ctx, wrap, query, matchCase, backward)
		}
		win.Post(func() { s.applyFound(r) })
	})
}

func (s *State) applyFound(r findResult) {
	if r.seq != s.find.seq {
		return
	}
	s.find.cancel = nil
	switch {
	case errors.Is(r.err, context.Canceled):
		s.find.status = ""
	case r.err != nil:
		s.find.status = r.err.Error()
	case !r.found:
		s.find.status = statusNone
		s.find.miss = r.key
	case r.key.version != s.Doc.Version():
		s.find.status = statusChanged
	default:
		s.find.status = ""
		s.Anchor, s.Caret = r.start, r.end
		s.hasGoal = false
		s.reveal()
	}
	s.changed()
}
