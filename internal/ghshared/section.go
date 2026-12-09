package ghshared

import "github.com/egoist/mygo/ui"

type SectionData[T any] struct {
	Items   []T
	Page    int
	More    bool
	Total   int
	Loading bool
	Loaded  bool
	Stale   bool
	Err     error
}

type Section[T, M any] struct {
	ID   string
	Meta M
	Open *ui.Signal[bool]
	Data *ui.Signal[SectionData[T]]
	Gen  int
}

func NewSection[T, M any](id string, open bool, meta M) *Section[T, M] {
	return &Section[T, M]{ID: id, Meta: meta, Open: ui.NewSignal(open), Data: ui.NewSignalFunc(SectionData[T]{}, nil)}
}

func (s *Section[T, M]) Update(fn func(d *SectionData[T])) {
	d := s.Data.Peek()
	fn(&d)
	s.Data.Set(d)
}

func (s *Section[T, M]) Toggle() {
	s.Open.Set(!s.Open.Peek())
}

func (s *Section[T, M]) NeedsLoad() bool {
	d := s.Data.Get()
	return s.Open.Get() && !d.Loading && (d.Stale || !d.Loaded && d.Err == nil)
}

func (s *Section[T, M]) Begin(more bool) (gen, page int) {
	s.Gen++
	page = 1
	s.Update(func(d *SectionData[T]) {
		d.Loading, d.Stale = true, false
		if more {
			page = d.Page + 1
		}
	})
	return s.Gen, page
}

func (s *Section[T, M]) Retry() (more bool) {
	s.Update(func(d *SectionData[T]) {
		d.Err = nil
		more = d.Loaded && len(d.Items) > 0
	})
	return more
}

func SectionRows[T, M, R any](sections []*Section[T, M], header func(s *Section[T, M], open bool, count int) R, body func(s *Section[T, M], d SectionData[T]) []R) []R {
	var rows []R
	for _, s := range sections {
		d, open := s.Data.Get(), s.Open.Get()
		rows = append(rows, header(s, open, len(d.Items)))
		if open {
			rows = append(rows, body(s, d)...)
		}
	}
	return rows
}
