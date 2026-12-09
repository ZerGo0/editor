package largefile

import (
	"strconv"
	"unicode/utf8"

	"github.com/ZerGo0/editor/internal/gotoline"
)

const columnScan = 64 << 10

type Position struct {
	Line     int64
	Column   int64
	Numbered bool
}

func (s *State) Revision() uint64 {
	return s.revision().Get()
}

func (s *State) Position() Position {
	d := s.Doc
	line, numbered := d.LineOf(s.Caret)
	p := Position{Line: line + 1, Numbered: numbered}
	if !numbered {
		return p
	}
	start, ok := d.LineStart(line)
	if !ok || s.Caret-start > columnScan {
		return p
	}
	if text, err := d.Slice(start, s.Caret); err == nil {
		p.Column = int64(gotoline.CharColumn(text, len(text)))
	}
	return p
}

func (s *State) LineChars(line int64) int {
	start, ok := s.Doc.LineStart(line)
	if !ok {
		return 0
	}
	text, err := s.Doc.Slice(start, lineEndOf(s.Doc, start))
	if err != nil {
		return 0
	}
	return utf8.RuneCountInString(text)
}

func (s *State) WhenCounted(fn func()) {
	s.Doc.IndexAll()
	if _, exact := s.Doc.LineCount(); exact {
		fn()
		return
	}
	s.counted = append(s.counted, fn)
}

func (s *State) runCounted() {
	if len(s.counted) == 0 {
		return
	}
	if _, exact := s.Doc.LineCount(); !exact {
		return
	}
	pending := s.counted
	s.counted = nil
	for _, fn := range pending {
		fn()
	}
}

func (s *State) GoTo(line int64, column int) {
	start, ok := s.Doc.LineStart(line - 1)
	if !ok {
		s.notice = "Line " + strconv.FormatInt(line, 10) + " is not indexed yet"
		return
	}
	offset := 0
	if text, err := s.Doc.Slice(start, lineEndOf(s.Doc, start)); err == nil {
		offset = gotoline.ByteColumn(text, column)
	}
	s.moveTo(start+int64(offset), false)
	s.changed()
}
