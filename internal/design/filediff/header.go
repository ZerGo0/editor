package filediff

import (
	"path"
	"strconv"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	CountHidden = -1
	arrowText   = "\u2192"
)

var (
	headerRow  = s.Of(s.Width(s.Fill), s.Height(token.HeaderHeight.Px()), s.NoShrink(true), s.Align(s.Center), s.Padding(0, token.PadRow.Px()), s.Gap(token.GapRowIcon.Px()))
	pathRow    = s.Of(s.Grow(1), s.MinWidth(0), s.Align(s.Center), s.Gap(0))
	pathPart   = s.Of(token.TextLabel.Attr(), s.SingleLine(true), s.Shrink(1), s.MinWidth(0))
	fixedLabel = s.Of(token.TextLabel.Attr(), s.SingleLine(true), s.NoShrink(true))
)

type HeaderOptions struct {
	Path     string
	OldPath  string
	Status   token.GitStatus
	Adds     int
	Dels     int
	Open     func() bool
	OnToggle func()
	Viewed   func() bool
	OnViewed func(on bool)
	Actions  func()
}

func Height() float32 { return token.HeaderHeight.Px() + 2*token.BorderWidth.Px() }

func Header(o HeaderOptions) ui.Element {
	p := token.Of()
	dir, name := path.Split(o.Path)
	bw := token.BorderWidth.Px()
	closed := func() bool { return o.Open == nil || !o.Open() }
	toggleLabel := func() string {
		if closed() {
			return "Expand " + o.Path
		}
		return "Collapse " + o.Path
	}
	slot := cardSlot(0).Key("file-header:" + o.Path).Style(s.When(closed, cardPadding(CardGap)))
	slot.Children(func() {
		ui.Column().Style(s.Width(s.Fill), s.Background(p.Layer.SectionHeader), s.BorderWidth(bw), s.BorderColor(p.Border.Default),
			s.Radius(cardRadius, cardRadius, 0, 0), s.When(closed, s.Radius(cardRadius))).Role(ui.RoleGroup).Label(o.Path).Children(func() {
			ui.Row().Style(headerRow).Children(func() {
				action.ExpandButton(ui.Untrack(toggleLabel), func() bool { return !closed() }, action.IconOptions{ID: "toggle"}).
					Label(toggleLabel).Tooltip(toggleLabel).OnClick(func() {
					if o.OnToggle != nil {
						o.OnToggle()
					}
				})
				badge.Decoration(o.Status)
				ui.Row().Style(pathRow).Tooltip(o.Path).Children(func() {
					if o.OldPath != "" && o.OldPath != o.Path {
						ui.Text(o.OldPath+" "+arrowText+" ").Style(pathPart, s.TextColor(p.Text.Secondary)).TruncateStart()
					}
					if dir != "" {
						ui.Text(dir).Style(pathPart, s.TextColor(p.Text.Secondary)).TruncateStart()
					}
					ui.Text(name).Style(token.TextStrong.Attr(), s.TextColor(p.Text.Primary), s.SingleLine(true), s.NoShrink(true))
				})
				Counts(o.Adds, o.Dels)
				if o.OnViewed != nil {
					viewedCheckbox(o)
				}
				if o.Actions != nil {
					action.Toolbar(o.Path).Children(o.Actions)
				}
			})
		})
	})
	return slot
}

func viewedCheckbox(o HeaderOptions) {
	viewed := ui.NewSignal(false)
	if o.Viewed != nil {
		ui.Watch(o.Viewed, func(on, _ bool) { viewed.Set(on) })
	}
	action.Checkbox("Viewed", viewed, action.ChoiceOptions{ID: "viewed:" + o.Path}).OnChange(func() { o.OnViewed(viewed.Peek()) })
}

func Counts(adds, dels int) {
	if adds == CountHidden || dels == CountHidden {
		return
	}
	p := token.Of()
	ui.Text("+"+strconv.Itoa(adds)).Style(fixedLabel, s.TextColor(p.Tone(token.ToneSuccess)))
	ui.Text("-"+strconv.Itoa(dels)).Style(fixedLabel, s.TextColor(p.Tone(token.ToneError)))
}
