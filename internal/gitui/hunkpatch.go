package gitui

import (
	"strings"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/egoist/mygo/ui/editor"
)

const hunkContext = 3

func hunkPatch(path, oldText, newText string, hunks []editor.DiffHunk, contextFromNew bool) []byte {
	if len(hunks) == 0 {
		return nil
	}
	oldLines, newLines := git.SplitLines(oldText), git.SplitLines(newText)
	oldNoEOL, newNoEOL := missingEOL(oldText), missingEOL(newText)
	side, sideNoEOL := oldLines, oldNoEOL
	if contextFromNew {
		side, sideNoEOL = newLines, newNoEOL
	}
	sideRange := func(h editor.DiffHunk) (int, int) {
		if contextFromNew {
			return clampRange(h.NewStart, h.NewEnd, len(newLines))
		}
		return clampRange(h.OldStart, h.OldEnd, len(oldLines))
	}
	var lines []git.Line
	context := func(from, to int) {
		for i := from; i < to; i++ {
			lines = append(lines, git.Line{Kind: ' ', Text: side[i], NoEOL: sideNoEOL && i == len(side)-1})
		}
	}
	changed, prevEnd, lead := false, 0, 0
	for i, h := range hunks {
		oStart, oEnd := clampRange(h.OldStart, h.OldEnd, len(oldLines))
		nStart, nEnd := clampRange(h.NewStart, h.NewEnd, len(newLines))
		s, e := sideRange(h)
		if i == 0 {
			prevEnd = max(0, s-hunkContext)
			lead = s - prevEnd
		}
		context(prevEnd, s)
		for i := oStart; i < oEnd; i++ {
			lines = append(lines, git.Line{Kind: '-', Text: oldLines[i], NoEOL: oldNoEOL && i == len(oldLines)-1})
		}
		for i := nStart; i < nEnd; i++ {
			lines = append(lines, git.Line{Kind: '+', Text: newLines[i], NoEOL: newNoEOL && i == len(newLines)-1})
		}
		changed = changed || oStart < oEnd || nStart < nEnd
		prevEnd = max(prevEnd, e)
	}
	if !changed {
		return nil
	}
	context(prevEnd, min(len(side), prevEnd+hunkContext))
	hk := git.Hunk{Lines: lines}
	for _, l := range lines {
		if l.Kind != '+' {
			hk.OldLines++
		}
		if l.Kind != '-' {
			hk.NewLines++
		}
	}
	oStart, _ := clampRange(hunks[0].OldStart, hunks[0].OldEnd, len(oldLines))
	nStart, _ := clampRange(hunks[0].NewStart, hunks[0].NewEnd, len(newLines))
	hk.OldStart = rangeStart(oStart-lead, hk.OldLines)
	hk.NewStart = rangeStart(nStart-lead, hk.NewLines)
	fd := git.FileDiff{OldPath: path, NewPath: path, Hunks: []git.Hunk{hk}}
	return git.BuildPatch(fd, func(int, int) bool { return true }, false)
}

func textPatch(path, oldText, newText string) []byte {
	d := &editor.DiffState{Old: editor.NewBuffer(oldText), New: editor.NewBuffer(newText)}
	return hunkPatch(path, oldText, newText, d.Hunks(), false)
}

func applyHunks(old, cur *editor.Buffer, hunks []editor.DiffHunk) string {
	var b strings.Builder
	at := 0
	for _, h := range hunks {
		b.WriteString(old.Slice(lineOffset(old, at), lineOffset(old, h.OldStart)))
		b.WriteString(cur.Slice(lineOffset(cur, h.NewStart), lineOffset(cur, h.NewEnd)))
		at = h.OldEnd
	}
	b.WriteString(old.Slice(lineOffset(old, at), old.Len()))
	return b.String()
}

func clampRange(start, end, n int) (int, int) {
	start = min(max(start, 0), n)
	end = min(max(end, start), n)
	return start, end
}

func rangeStart(first0, lines int) int {
	if lines == 0 {
		return first0
	}
	return first0 + 1
}

func missingEOL(text string) bool {
	return text != "" && !strings.HasSuffix(text, "\n")
}
