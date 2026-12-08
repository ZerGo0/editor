package prui

import (
	"errors"

	"github.com/egoist/mygo/ui"
)

var errOtherRepo = errors.New("This pull request belongs to another repository.")

const sideStateKey = "prui.side"

type sideMemo struct {
	Open   map[string]bool `json:"open,omitempty"`
	Search string          `json:"search,omitempty"`
}

func (s *sideState) everySection() []*section {
	return append([]*section{s.current, s.changes}, s.sections()...)
}

func (s *sideState) memo() sideMemo {
	m := sideMemo{Open: map[string]bool{}}
	for _, sec := range s.everySection() {
		m.Open[sec.id] = sec.open.Peek()
	}
	if search := s.search.Peek(); search != nil {
		m.Search = search.query
	}
	return m
}

func (s *sideState) restore(m sideMemo) {
	if m.Search != "" {
		s.field.Set(m.Search)
		s.search.Set(newSearchSection(m.Search))
	}
	for _, sec := range s.everySection() {
		if open, ok := m.Open[sec.id]; ok {
			sec.open.Set(open)
		}
	}
}

func (p *PRs) sideMemo() sideMemo {
	if p.sideRestored {
		p.saved = ui.Untrack(p.side.Peek().memo)
	}
	return p.saved
}
