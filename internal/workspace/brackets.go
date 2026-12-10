package workspace

import (
	"log"
	"slices"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/bracketcolor"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/settings"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui/editor"
)

const (
	bracketMargin   = 200
	bracketMaxBytes = 2 << 20
)

type bracketScan struct {
	running  bool
	scanned  bracketWindow
	shown    bracketWindow
	dark     bool
	brackets []bracketcolor.Bracket
}

type bracketWindow struct {
	version  uint64
	lang     *editor.Language
	from, to int
}

func (b bracketWindow) covers(want bracketWindow, first, last int) bool {
	return b.version == want.version && b.lang == want.lang && first >= b.from && last <= b.to
}

func isBracketColor(r editor.Replacement) bool { return r.Content == nil }

func (w *Workspace) initBrackets() {
	w.brackets = map[*editor.State]*bracketScan{}
}

func bracketPalette(p *token.Palette) []s.Color {
	return []s.Color{p.Severity.Warning, p.Accent.Base, p.Severity.Success}
}

func (w *Workspace) colorBrackets(tab *layout.Tab) ([]editor.Replacement, bool) {
	st := tab.Editor
	buf := st.Buffer
	lang := buf.Language()
	if !w.settings.Bool(settings.BracketColors) || !bracketcolor.Supports(lang) || buf.Len() > bracketMaxBytes {
		if _, ok := w.brackets[st]; ok {
			delete(w.brackets, st)
			return nil, true
		}
		return nil, false
	}
	scan := w.brackets[st]
	if scan == nil {
		scan = &bracketScan{}
		w.brackets[st] = scan
	}
	first, last := st.VisibleLines()
	want := bracketWindow{version: buf.Version(), lang: lang}
	if !scan.scanned.covers(want, first, last) {
		want.from, want.to = max(0, first-bracketMargin), last+bracketMargin
		w.startBracketScan(scan, buf, want)
		if !scan.scanned.covers(want, first, last) {
			return nil, false
		}
	}
	t := token.Of()
	if scan.shown == scan.scanned && scan.dark == t.Dark {
		return nil, false
	}
	scan.shown, scan.dark = scan.scanned, t.Dark
	colors := bracketPalette(t)
	rs := make([]editor.Replacement, 0, len(scan.brackets))
	for _, b := range scan.brackets {
		color := t.Severity.Error
		if !b.Unexpected {
			color = colors[b.Depth%len(colors)]
		}
		rs = append(rs, editor.Replacement{Start: b.Offset, End: b.Offset + 1, Text: string(b.Char), Color: color})
	}
	return rs, true
}

func (w *Workspace) startBracketScan(scan *bracketScan, buf *editor.Buffer, want bracketWindow) {
	if scan.running {
		return
	}
	snap := buf.Snapshot()
	if w.win == nil {
		bs, err := bracketcolor.Scan(w.ctx, snap, want.lang, want.from, want.to)
		w.bracketsScanned(scan, want, bs, err)
		return
	}
	scan.running = true
	applog.Go(func() {
		bs, err := bracketcolor.Scan(w.ctx, snap, want.lang, want.from, want.to)
		w.updateQuietly(func() bool {
			scan.running = false
			return w.bracketsScanned(scan, want, bs, err) || buf.Version() != want.version
		})
	})
}

func (w *Workspace) bracketsScanned(scan *bracketScan, done bracketWindow, bs []bracketcolor.Bracket, err error) bool {
	if err != nil {
		if w.ctx.Err() == nil {
			log.Printf("bracket colors: %v", err)
		}
		return false
	}
	changed := !slices.Equal(scan.brackets, bs)
	scan.scanned, scan.brackets = done, bs
	return changed
}

func (w *Workspace) dropUnusedBrackets() {
	editors := map[*editor.State]bool{}
	for _, t := range w.tabs() {
		editors[t.Editor] = true
	}
	for st := range w.brackets {
		if !editors[st] {
			delete(w.brackets, st)
		}
	}
	for st := range w.unicode.views {
		if !editors[st] {
			delete(w.unicode.views, st)
		}
	}
}
