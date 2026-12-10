package bracketcolor

import (
	"context"
	"strings"

	"github.com/egoist/mygo/ui/editor"
)

const (
	cancelCheckLines = 1024
	pairable         = "()[]{}"
)

type Text interface {
	Len() int
	LineCount() int
	LineStart(i int) int
	Chunks(start, end int, fn func(text string) bool)
}

type Bracket struct {
	Offset     int
	Depth      int
	Char       byte
	Unexpected bool
}

type pairs struct {
	opens, closes string
}

func pairsOf(lang *editor.Language) pairs {
	var p pairs
	if lang == nil {
		return p
	}
	for _, b := range lang.Brackets {
		if len(b.Open) == 1 && len(b.Close) == 1 && containsByte(pairable, b.Open[0]) && containsByte(pairable, b.Close[0]) {
			p.opens += b.Open
			p.closes += b.Close
		}
	}
	return p
}

func containsByte(s string, b byte) bool {
	for i := range len(s) {
		if s[i] == b {
			return true
		}
	}
	return false
}

func indexByte(s string, b byte) int {
	for i := range len(s) {
		if s[i] == b {
			return i
		}
	}
	return -1
}

func lastIndex(stack []int, k int) int {
	for i := len(stack) - 1; i >= 0; i-- {
		if stack[i] == k {
			return i
		}
	}
	return -1
}

func Supports(lang *editor.Language) bool {
	return pairsOf(lang).opens != ""
}

func Scan(ctx context.Context, text Text, lang *editor.Language, from, to int) ([]Bracket, error) {
	p := pairsOf(lang)
	if p.opens == "" {
		return nil, nil
	}
	s := scanner{ctx: ctx, lang: lang, pairs: p, keepFrom: lineOffset(text, from)}
	s.lines(text, lineOffset(text, to+1))
	if s.err != nil {
		return nil, s.err
	}
	return s.out, nil
}

func lineOffset(text Text, line int) int {
	if line >= text.LineCount() {
		return text.Len()
	}
	return text.LineStart(line)
}

type scanner struct {
	ctx      context.Context
	lang     *editor.Language
	pairs    pairs
	keepFrom int
	lineNo   int
	state    uint64
	stack    []int
	tokens   []editor.Token
	out      []Bracket
	err      error
}

func (s *scanner) lines(text Text, end int) {
	var carry []byte
	at, start := 0, 0
	text.Chunks(0, end, func(chunk string) bool {
		for len(chunk) > 0 {
			i := strings.IndexByte(chunk, '\n')
			if i < 0 {
				carry = append(carry, chunk...)
				at += len(chunk)
				return true
			}
			line := chunk[:i]
			if len(carry) > 0 {
				line = string(append(carry, line...))
				carry = carry[:0]
			}
			if !s.line(line, start) {
				return false
			}
			at += i + 1
			start, chunk = at, chunk[i+1:]
		}
		return true
	})
	if s.err == nil && end == text.Len() && start < end {
		s.line(string(carry), start)
	}
}

func (s *scanner) line(line string, start int) bool {
	if s.lineNo%cancelCheckLines == 0 {
		if s.err = s.ctx.Err(); s.err != nil {
			return false
		}
	}
	s.lineNo++
	s.tokens = s.tokens[:0]
	if s.lang.Tokenizer != nil {
		s.tokens, s.state = s.lang.Tokenizer.Tokenize(line, s.state, s.tokens)
	}
	tok := 0
	for j := range len(line) {
		for tok < len(s.tokens) && s.tokens[tok].End <= j {
			tok++
		}
		if tok < len(s.tokens) && !code(s.tokens[tok].Kind) {
			continue
		}
		s.bracket(line[j], start+j)
	}
	return true
}

func (s *scanner) bracket(c byte, offset int) {
	keep := offset >= s.keepFrom
	if k := indexByte(s.pairs.opens, c); k >= 0 {
		if keep {
			s.out = append(s.out, Bracket{Offset: offset, Depth: len(s.stack), Char: c})
		}
		s.stack = append(s.stack, k)
		return
	}
	k := indexByte(s.pairs.closes, c)
	if k < 0 {
		return
	}
	b := Bracket{Offset: offset, Depth: len(s.stack), Char: c, Unexpected: true}
	if at := lastIndex(s.stack, k); at >= 0 {
		s.stack = s.stack[:at]
		b.Depth, b.Unexpected = at, false
	}
	if keep {
		s.out = append(s.out, b)
	}
}

func code(k editor.TokenKind) bool {
	return k != editor.TokenString && k != editor.TokenComment && k != editor.TokenRegexp && k != editor.TokenEscape && k != editor.TokenCode
}
