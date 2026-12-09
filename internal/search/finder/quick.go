package finder

import (
	"context"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"unicode/utf8"

	"github.com/ZerGo0/editor/internal/fuzzy"
	"github.com/ZerGo0/editor/internal/gotoline"
	"github.com/ZerGo0/editor/internal/palette"
	"github.com/ZerGo0/editor/internal/search/everywhere"
	"github.com/ZerGo0/editor/internal/search/symbols"
)

type activeDoc struct {
	path  string
	text  string
	lang  string
	lines int
}

type quickInput struct {
	env     Env
	tab     Tab
	query   string
	active  activeDoc
	current string
	recent  []palette.Item
	other   []palette.Item
}

func (d *Dialog) quickInput() quickInput {
	in := quickInput{env: d.env, tab: d.Tab(), query: strings.TrimSpace(d.st.query.Peek())}
	switch in.tab {
	case TabActions:
		if d.env.Commands != nil {
			in.recent, in.other = d.env.Commands()
		}
	case TabFiles:
		in.active = d.activeDocument(wantsDocument(in.query))
		if in.query == "" {
			in.current = in.active.path
		}
	}
	return in
}

func wantsDocument(query string) bool {
	return strings.HasPrefix(query, prefixEditorSymbols) || strings.HasPrefix(query, prefixLine)
}

func (d *Dialog) activeDocument(withText bool) activeDoc {
	h := d.env.Host
	path := h.ActivePath()
	if path == "" {
		return activeDoc{}
	}
	buf := h.Buffer(path)
	if buf == nil || !withText {
		return activeDoc{path: path}
	}
	text := buf.String()
	doc := activeDoc{path: path, text: text, lines: buf.LineCount()}
	if lang := h.Language(path, text); lang != nil {
		doc.lang = lang.Name
	}
	return doc
}

func (in quickInput) compute(ctx context.Context, sess *everywhere.Session) []entry {
	switch in.tab {
	case TabAll:
		return in.all(sess)
	case TabActions:
		return in.actions()
	case TabFiles:
		return in.files(ctx, sess)
	}
	return nil
}

func (in quickInput) all(sess *everywhere.Session) []entry {
	if sess == nil {
		return nil
	}
	var out []entry
	if in.query == "" {
		recents := sess.Recent(recentFetchLimit)
		for _, r := range recents[:min(len(recents), recentLimit)] {
			out = append(out, fileEntry(r, groupRecentFiles))
		}
		if extra := len(recents) - recentLimit; extra > 0 {
			out = append(out, moreEntry(groupRecentFiles, TabFiles, extra, "recent file", "recent files"))
		}
		return out
	}
	files, total := sess.Files(in.query, allSectionLimit)
	for _, r := range files {
		out = append(out, fileEntry(r, groupFiles))
	}
	if extra := total - len(files); extra > 0 {
		out = append(out, moreEntry(groupFiles, TabFiles, extra, "file", "files"))
	}
	actions, total := sess.Actions(in.query, allSectionLimit)
	for _, r := range actions {
		out = append(out, actionEntry(r, groupActions))
	}
	if extra := total - len(actions); extra > 0 {
		out = append(out, moreEntry(groupActions, TabActions, extra, "action", "actions"))
	}
	return out
}

func (in quickInput) actions() []entry {
	recent, other := palette.Filter(in.recent, in.query), palette.Filter(in.other, in.query)
	var out []entry
	add := func(items []palette.Item, group string) {
		for _, it := range items {
			e := entry{kind: kindAction, group: group, label: it.Label, keys: it.Keys, positions: it.Positions, actionID: it.ID}
			out = append(out, e)
		}
	}
	if len(recent) == 0 {
		add(other, "")
		return out
	}
	add(recent, groupRecentlyUsed)
	add(other, groupOtherCommands)
	return out
}

func (in quickInput) files(ctx context.Context, sess *everywhere.Session) []entry {
	q := strings.TrimLeft(in.query, " ")
	switch {
	case strings.HasPrefix(q, prefixHelp):
		return helpEntries()
	case strings.HasPrefix(q, prefixLine):
		return in.line(strings.TrimPrefix(q, prefixLine))
	case strings.HasPrefix(q, prefixEditorSymbols):
		return in.editorSymbols(strings.TrimLeft(strings.TrimPrefix(q, prefixEditorSymbols), " "))
	case strings.HasPrefix(q, prefixSymbols):
		return in.workspaceSymbols(ctx, sess, strings.TrimLeft(strings.TrimPrefix(q, prefixSymbols), " "))
	}
	return in.fileResults(sess, q)
}

func splitLineSuffix(q string) (name string, line int, ok bool) {
	i := strings.LastIndex(q, prefixLine)
	if i < 0 {
		return q, 0, false
	}
	digits := q[i+len(prefixLine):]
	name = strings.TrimSpace(q[:i])
	if name == "" || strings.Trim(digits, "0123456789") != "" {
		return q, 0, false
	}
	if digits == "" {
		return name, 0, false
	}
	n, err := strconv.Atoi(digits)
	if err != nil {
		return q, 0, false
	}
	return name, max(n-1, 0), true
}

func (in quickInput) fileResults(sess *everywhere.Session, q string) []entry {
	if sess == nil {
		return nil
	}
	q, line, hasLine := splitLineSuffix(q)
	rs, _ := sess.Files(q, filesLimit+1)
	rs = slices.DeleteFunc(rs, func(r everywhere.Result) bool { return in.current != "" && r.Path == in.current })
	hasRecent := slices.ContainsFunc(rs, func(r everywhere.Result) bool { return r.Recent })
	var out []entry
	for _, wantRecent := range []bool{true, false} {
		group := ""
		switch {
		case hasRecent && wantRecent:
			group = groupRecentlyOpened
		case hasRecent:
			group = groupFileResults
		}
		for _, r := range rs {
			if r.Recent == wantRecent {
				e := fileEntry(r, group)
				e.line, e.hasPos = line, hasLine
				out = append(out, e)
			}
		}
	}
	return out[:min(len(out), filesLimit)]
}

func (in quickInput) workspaceSymbols(ctx context.Context, sess *everywhere.Session, q string) []entry {
	if q == "" || sess == nil {
		return nil
	}
	rs, _ := sess.Symbols(ctx, q, symbolsLimit)
	out := make([]entry, len(rs))
	for i, r := range rs {
		out[i] = symbolEntry(r, "")
	}
	return out
}

func (in quickInput) editorSymbols(q string) []entry {
	if in.active.lang == "" || in.active.text == "" {
		return nil
	}
	syms := symbols.Scan(in.active.lang, in.active.text)
	rs := fuzzy.Filter(q, len(syms), func(i int) string { return syms[i].Name })
	out := make([]entry, len(rs))
	for i, r := range rs {
		s := syms[r.Index]
		out[i] = entry{kind: kindSymbol, label: s.Name, detail: s.Container, positions: r.Match.Positions, path: in.active.path, line: s.Line, col: s.Col, hasPos: true}
	}
	return out
}

func (in quickInput) line(q string) []entry {
	if in.active.path == "" || in.active.lines == 0 {
		return nil
	}
	lines := strings.Split(in.active.text, "\n")
	t := gotoline.Parse(q, in.active.lines, func(line int) int { return utf8.RuneCountInString(lines[line]) })
	if !t.LineOK {
		return []entry{{kind: kindHint, label: "Type a line number between 1 and " + strconv.Itoa(in.active.lines), query: prefixLine}}
	}
	col := gotoline.ByteColumn(lines[t.Line-1], t.CaretColumn())
	return []entry{{kind: kindLine, label: t.Label(0, 0, in.active.lines), path: in.active.path, line: t.Line - 1, col: col, hasPos: true}}
}

var quickHelp = []struct{ prefix, detail string }{
	{prefixActions, "Show and Run Commands"},
	{prefixEditorSymbols, "Go to Symbol in Editor"},
	{prefixSymbols, "Go to Symbol in Workspace"},
	{prefixLine, "Go to Line/Column"},
	{prefixText, "Search for Text in Files"},
}

func helpEntries() []entry {
	out := make([]entry, len(quickHelp))
	for i, h := range quickHelp {
		out[i] = entry{kind: kindHint, label: h.prefix, detail: h.detail, query: h.prefix}
	}
	return out
}

func relTo(root, p string) string {
	if len(p) > len(root) && p[len(root)] == filepath.Separator && strings.HasPrefix(p, root) {
		if rest := p[len(root)+1:]; filepath.IsLocal(rest) && filepath.Clean(rest) == rest {
			return filepath.ToSlash(rest)
		}
	}
	if r, err := filepath.Rel(root, p); err == nil && filepath.IsLocal(r) {
		return filepath.ToSlash(r)
	}
	return p
}
