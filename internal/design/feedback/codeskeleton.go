package feedback

import (
	"strings"

	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	SkeletonCodeLines            = 40
	skeletonDiffAdds             = 3
	skeletonDiffDels             = 2
	skeletonDiffMaxLines         = 60
	skeletonDiffAround           = 8
	skeletonFontSize     float32 = 13
	codeIndent                   = "    "
	codeWordsMin                 = 2
	codeWordsSpan                = 4
	lineEnd                      = "\n"
)

const (
	SkeletonBase = iota
	SkeletonOld
	SkeletonNew
)

var (
	codeIndents = []int{0, 1, 1, 2, 2, 1, 0, 0, 1, 2, 3, 2, 1, 0}
	versionInks = []string{placeholderInk, "o", "z"}
	editorFill  = s.Of(s.Grow(1), s.Width(s.Fill), s.MinHeight(0))
)

func SkeletonCode(first, lines, version int) string {
	ink := versionInks[version%len(versionInks)]
	var b strings.Builder
	for i := first; i < first+lines; i++ {
		b.WriteString(strings.Repeat(codeIndent, codeIndents[i%len(codeIndents)]))
		b.WriteString(placeholder(i, codeWordsMin+i%codeWordsSpan, ink))
		b.WriteString(lineEnd)
	}
	return b.String()
}

func SkeletonDiff(adds, dels int) (oldText, newText string) {
	if adds < 0 || dels < 0 {
		adds, dels = skeletonDiffAdds, skeletonDiffDels
	}
	adds, dels = min(adds, skeletonDiffMaxLines), min(dels, skeletonDiffMaxLines)
	lead := SkeletonCode(0, skeletonDiffAround, SkeletonBase)
	tail := SkeletonCode(skeletonDiffAround+max(adds, dels), skeletonDiffAround, SkeletonBase)
	return lead + SkeletonCode(skeletonDiffAround, dels, SkeletonOld) + tail, lead + SkeletonCode(skeletonDiffAround, adds, SkeletonNew) + tail
}

func SkeletonEditor(st *editor.State) {
	if p := token.Of(); p.IsSkeleton() {
		st.Font, st.Theme, st.NoActiveLine = skeletonFont(st.Font), p.CodeTheme(), true
	}
}

func skeletonFont(f editor.Font) editor.Font {
	f.Family = token.FontSkeleton
	if f.Size == 0 {
		f.Size = skeletonFontSize
	}
	return f
}

func CodeSkeleton(label string, lines int, configure func(*editor.State)) ui.Element {
	return Skeleton(label, func() {
		text := strings.TrimSuffix(SkeletonCode(0, lines, SkeletonBase), lineEnd)
		st := &editor.State{Buffer: editor.NewBuffer(text), ReadOnly: true}
		if configure != nil {
			configure(st)
		}
		SkeletonEditor(st)
		editor.View(st).Style(editorFill)
	}).Style(s.Grow(1))
}

func DiffSkeleton(label string, adds, dels int, configure func(*editor.DiffState)) ui.Element {
	return Skeleton(label, func() {
		oldText, newText := SkeletonDiff(adds, dels)
		d := &editor.DiffState{Old: editor.NewBuffer(oldText), New: editor.NewBuffer(newText)}
		if configure != nil {
			configure(d)
		}
		d.Font, d.Theme, d.Editable = skeletonFont(d.Font), token.Of().CodeTheme(), false
		d.LineSelection, d.OnGutterButton = false, nil
		editor.DiffView(d).Style(editorFill)
	}).Style(s.Grow(1))
}
