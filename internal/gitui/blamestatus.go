package gitui

import (
	"errors"
	"fmt"
	"regexp"
	"time"
	"unicode/utf8"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/chrome"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	defaultShortHashLength = 7
	blameStatusName        = "Git Blame Information"
	notCommittedStagedText = "Not Committed Yet (Staged)"
	blameStatusID          = "git-blame"
	blameSubjectMax        = 50
	blameDateFormat        = "1/2/2006, 3:04:05 PM"
	nowLimit               = 30 * time.Second
	daysPerWeek            = 7
	daysPerMonth           = 30
	daysPerYear            = 365
)

var blameToken = regexp.MustCompile(`\$\{(.+?)\}`)

type blameEntry struct {
	key    string
	loaded bool
	failed bool
	lines  map[int]git.BlameLine
	head   *editor.Buffer
}

type caretBlame struct {
	rev      *ui.Signal[int]
	entries  map[string]*blameEntry
	headDiff *editor.DiffState
	workDiff *editor.DiffState
	deco     *editor.State
	decoKey  string
}

type lineBlame struct {
	text string
	line git.BlameLine
}

func (l lineBlame) committed() bool {
	return l.line.OID != ""
}

type blameShown struct {
	st      *editor.State
	line    int
	version uint64
	deco    string
	status  bool
	text    string
	tip     string
	oid     string
}

func (g *Git) caretBlameShown() blameShown {
	s := g.settings.Get()
	if !s.BlameStatusBar && !s.BlameDecoration {
		return blameShown{}
	}
	path, st := g.h.ActivePath(), g.h.ActiveEditor()
	b, ok := g.caretBlameAt(path, st)
	if !ok {
		return blameShown{}
	}
	now := time.Now()
	shown := blameShown{}
	if s.BlameDecoration {
		shown.st, shown.line, shown.version = st, st.CursorPos().Line, st.Buffer.Version()
		shown.deco = b.text
		if b.committed() {
			shown.deco = g.formatBlame(s.BlameDecorationTemplate, b.line, now)
		}
	}
	if s.BlameStatusBar {
		shown.status, shown.text = true, b.text
		if b.committed() {
			shown.text = g.formatBlame(s.BlameStatusTemplate, b.line, now)
			shown.tip = g.blameTooltip(b.line, now)
			shown.oid = b.line.OID
		}
	}
	return shown
}

func (g *Git) BlameStatusItem() {
	shown := ui.NewMemo(g.caretBlameShown)
	ui.Watch(shown.Get, func(v, _ blameShown) { g.decorateBlame(v.st, v.deco) })
	ui.DynamicOn(func() blameShown { return statusPart(shown.Get()) }, func(v blameShown) {
		if !v.status {
			return
		}
		opts := chrome.StatusOptions{Icon: icons.Commit, Label: blameStatusName, Tooltip: blameStatusName, ID: blameStatusID}
		if v.oid != "" {
			opts.Tooltip = v.tip
			opts.OnClick = func() { g.openCommitOID(v.oid) }
		}
		chrome.StatusItem(v.text, opts)
	})
}

func statusPart(v blameShown) blameShown {
	return blameShown{status: v.status, text: v.text, tip: v.tip, oid: v.oid}
}

func (g *Git) caretBlameAt(path string, st *editor.State) (lineBlame, bool) {
	if !g.ready() || g.status() == nil || g.status().OID == "" || st == nil || st.Buffer == nil || path == "" {
		return lineBlame{}, false
	}
	rel, ok := g.paths.rel(path)
	if !ok || g.isUntracked(rel) {
		return lineBlame{}, false
	}
	cb := &g.caret
	base := g.Base(path)
	e := g.loadCaretBlame(rel)
	if e == nil || !e.loaded || e.failed {
		return lineBlame{}, false
	}
	buf, line := st.Buffer, st.CursorPos().Line
	if base != nil {
		cb.workDiff = sameDiff(cb.workDiff, base, buf)
		if containsLine(cb.workDiff.Hunks(), line) {
			return lineBlame{text: notCommittedText}, true
		}
	}
	cb.headDiff = sameDiff(cb.headDiff, e.head, buf)
	hunks := cb.headDiff.Hunks()
	if containsLine(hunks, line) {
		return lineBlame{text: notCommittedStagedText}, true
	}
	bl, ok := e.lines[originalLine(hunks, line)]
	return lineBlame{line: bl}, ok
}

func (g *Git) loadCaretBlame(rel string) *blameEntry {
	cb := &g.caret
	cb.rev.Get()
	facts := g.statusFacts()
	oid, staged := g.status().OID, facts.staged[rel] || facts.conflicted[rel]
	key := fmt.Sprintf("%s:%t", oid, staged)
	if e := cb.entries[rel]; e != nil && e.key == key {
		return e
	}
	var head *editor.Buffer
	if !staged {
		base := g.bases[rel]
		if base == nil || base.loading && base.buf == nil {
			return nil
		}
		head = base.buf
	}
	if _, ok := cb.entries[rel]; !ok {
		evictOne(cb.entries, maxBases)
	}
	e := &blameEntry{key: key, head: head}
	cb.entries[rel] = e
	r := g.repo
	applog.Go(func() {
		var data []byte
		var err error
		if head == nil {
			data, err = r.Show(g.ctx, oid, rel)
		}
		var lines []git.BlameLine
		switch {
		case errors.Is(err, git.ErrNotFound):
			data, err = nil, nil
		case err == nil:
			lines, err = r.Blame(g.ctx, rel, oid, nil)
		}
		g.post(func() {
			if cb.entries[rel] != e {
				return
			}
			defer cb.rev.Set(cb.rev.Peek() + 1)
			e.loaded, e.failed = true, err != nil
			if e.head == nil {
				e.head = editor.NewBuffer(string(data))
			}
			e.lines = make(map[int]git.BlameLine, len(lines))
			for _, bl := range lines {
				e.lines[bl.Line-1] = bl
			}
		})
	})
	return nil
}

func sameDiff(d *editor.DiffState, old, cur *editor.Buffer) *editor.DiffState {
	if d != nil && d.Old == old && d.New == cur {
		return d
	}
	return &editor.DiffState{Old: old, New: cur}
}

func containsLine(hunks []editor.DiffHunk, line int) bool {
	for _, h := range hunks {
		if line >= h.NewStart && line < h.NewEnd {
			return true
		}
	}
	return false
}

func originalLine(hunks []editor.DiffHunk, line int) int {
	shift := 0
	for _, h := range hunks {
		if h.NewEnd > line {
			break
		}
		shift = h.NewEnd - h.OldEnd
	}
	return line - shift
}

func (g *Git) decorateBlame(st *editor.State, text string) {
	cb := &g.caret
	key := ""
	if st != nil {
		pos := st.CursorPos()
		key = fmt.Sprintf("%d:%d:%s", pos.Line, st.Buffer.Version(), text)
	}
	if cb.deco == st && cb.decoKey == key {
		return
	}
	if cb.deco != nil && !g.annotatedState(cb.deco) {
		cb.deco.SetInlays(nil)
	}
	cb.deco, cb.decoKey = st, key
	if st == nil || g.annotatedState(st) {
		return
	}
	buf := st.Buffer
	line := st.CursorPos().Line
	off := buf.Offset(editor.Pos{Line: line, Col: len(buf.Line(line))})
	st.SetInlays([]editor.Inlay{{Offset: off, Text: blameGap + text, Trailing: true, Ellipsis: blameEllipsis}})
}

func (g *Git) annotatedState(st *editor.State) bool {
	for _, b := range g.blames {
		if b.st == st {
			return true
		}
	}
	return false
}

func (g *Git) shortHashLength() int {
	return max(g.settings.Get().ShortHashLength, defaultShortHashLength)
}

func (g *Git) formatBlame(template string, bl git.BlameLine, now time.Time) string {
	hashShort := bl.OID[:min(len(bl.OID), g.shortHashLength())]
	tokens := map[string]string{
		"hash":          bl.OID,
		"hashShort":     hashShort,
		"subject":       truncateText(bl.Summary, blameSubjectMax),
		"authorName":    bl.Author,
		"authorEmail":   "",
		"authorDate":    bl.Time.Local().Format(blameDateFormat),
		"authorDateAgo": fromNow(bl.Time, now),
	}
	return blameToken.ReplaceAllStringFunc(template, func(m string) string {
		if v, ok := tokens[m[2:len(m)-1]]; ok {
			return v
		}
		return m
	})
}

func (g *Git) blameTooltip(bl git.BlameLine, now time.Time) string {
	return fmt.Sprintf("%s, %s (%s)\n\n%s\n\n%s", bl.Author, fromNow(bl.Time, now), bl.Time.Local().Format(blameDateFormat),
		bl.Summary, bl.OID[:min(len(bl.OID), g.shortHashLength())])
}

func truncateText(s string, n int) string {
	if utf8.RuneCountInString(s) <= n {
		return s
	}
	return string([]rune(s)[:n]) + blameEllipsis
}

func fromNow(t, now time.Time) string {
	d := now.Sub(t)
	if d < nowLimit {
		return "now"
	}
	day := hoursPerDay * time.Hour
	unit := func(n int, one, many string) string {
		if n == 1 {
			return fmt.Sprintf("%d %s ago", n, one)
		}
		return fmt.Sprintf("%d %s ago", n, many)
	}
	switch {
	case d < time.Minute:
		return unit(int(d/time.Second), "second", "seconds")
	case d < time.Hour:
		return unit(int(d/time.Minute), "minute", "minutes")
	case d < day:
		return unit(int(d/time.Hour), "hour", "hours")
	case d < daysPerWeek*day:
		return unit(int(d/day), "day", "days")
	case d < daysPerMonth*day:
		return unit(int(d/(daysPerWeek*day)), "week", "weeks")
	case d < daysPerYear*day:
		return unit(int(d/(daysPerMonth*day)), "month", "months")
	}
	return unit(int(d/(daysPerYear*day)), "year", "years")
}
