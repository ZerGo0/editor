package list

import (
	"slices"
	"strings"

	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	TitleShare        = 0.6
	descriptionShrink = 8
	pillSeparator     = ", "
)

type Pill struct {
	Text    string
	Short   string
	Icon    *ui.SVG
	Tone    token.Tone
	Tooltip string
}

type pillTag struct {
	text string
	opts badge.TagOptions
}

type pillFit struct {
	compact bool
	n       int
}

func ObserveWidth(el ui.Element) func() float32 {
	size := el.Size()
	return func() float32 { return size.Get().Width }
}

func (p Pill) tag(compact bool) pillTag {
	text := p.Text
	if compact {
		text = p.Short
	}
	return pillTag{text: text, opts: badge.TagOptions{Tone: p.Tone, Icon: p.Icon, Tooltip: p.Tooltip, MaxWidth: token.PillNameMaxWidth.Px()}}
}

func tags(pills []Pill, compact bool) []pillTag {
	out := make([]pillTag, len(pills))
	for i, p := range pills {
		out[i] = p.tag(compact)
	}
	return out
}

func tagsWidth(tags []pillTag) float32 {
	var w float32
	for _, t := range tags {
		w += badge.TagWidth(t.text, t.opts) + token.GapInline.Px()
	}
	return w
}

func iconPills(pills []Pill) []Pill {
	var out []Pill
	for _, p := range pills {
		if p.Icon != nil {
			out = append(out, p)
		}
	}
	return out
}

func (st State) width() float32 {
	if st.Width == nil {
		return 0
	}
	return st.Width()
}

func (st State) fixedWidth(it Item) float32 {
	w := 2*token.PadRow.Px() + it.LeadingWidth + it.TrailingWidth
	if st.indented() {
		w += float32(st.Depth)*token.IndentStep.Px() + token.TwistieWidth.Px()
	}
	if it.Git != token.GitNone {
		w += token.DecorationWidth.Px()
	}
	if it.Leading != nil || it.Icon != nil {
		w += token.GapRowIcon.Px()
	}
	if it.Icon != nil {
		w += token.IconSize.Px()
	}
	return w
}

func titleWidth(it Item) float32 {
	weight := token.TextBody.Weight()
	if it.Strong {
		weight = token.WeightSemibold
	}
	return ui.ShapeText(it.Label, s.Of(s.FontSize(token.TextBody.Px()), s.FontWeight(s.Weight(weight))), 0).Width
}

func descriptionWidth(it Item) float32 {
	w := ui.ShapeText(it.Description, s.Of(s.FontSize(token.TextLabel.Px()), s.FontWeight(s.Weight(token.TextLabel.Weight()))), 0).Width
	return w + token.GapRowIcon.Px()
}

func (st State) showDescription(it Item) bool {
	if it.Description == "" {
		return false
	}
	w := st.width()
	if w <= 0 {
		return true
	}
	return titleWidth(it)+descriptionWidth(it) <= w-st.fixedWidth(it)
}

func (st State) fitPills(it Item, description bool) pillFit {
	full := pillFit{n: len(it.Pills)}
	w := st.width()
	if len(it.Pills) == 0 || w <= 0 {
		return full
	}
	need := min(titleWidth(it), TitleShare*w)
	room := w - st.fixedWidth(it) - need
	if description {
		room -= descriptionWidth(it)
	}
	if tagsWidth(tags(it.Pills, false)) <= room {
		return full
	}
	compact := tags(iconPills(it.Pills), true)
	for len(compact) > 0 && tagsWidth(compact) > room {
		compact = compact[:len(compact)-1]
	}
	return pillFit{compact: true, n: len(compact)}
}

func (f pillFit) shown(pills []Pill) []pillTag {
	if !f.compact {
		return tags(pills, false)
	}
	return tags(iconPills(pills)[:f.n], true)
}

func (f pillFit) dropped(pills []Pill) []Pill {
	if !f.compact {
		return nil
	}
	return droppedPills(pills, iconPills(pills)[:f.n])
}

func droppedPills(all, shown []Pill) []Pill {
	var out []Pill
	for _, p := range all {
		if !slices.ContainsFunc(shown, func(q Pill) bool { return q == p }) {
			out = append(out, p)
		}
	}
	return out
}

func droppedNames(pills []Pill) string {
	names := make([]string, len(pills))
	for i, p := range pills {
		names[i] = p.Tooltip
		if names[i] == "" {
			names[i] = p.Text
		}
	}
	return strings.Join(names, pillSeparator)
}
