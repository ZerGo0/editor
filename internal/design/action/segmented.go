package action

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type SegmentedOptions struct {
	Disabled func() bool
	ID       string
}

var (
	segmentedShape = s.Of(s.Height(token.ControlHeight.Px()), s.Padding(token.GapTight.Px()), s.Gap(token.GapTight.Px()), s.Align(s.Center),
		s.NoShrink(true), s.Radius(token.RadiusControl.Px()), s.BorderWidth(token.BorderWidth.Px()))
	segmentShape = s.Of(s.Height(s.Fill), s.Padding(0, token.PadControlX.Px()), s.Radius(token.RadiusInline.Px()), s.Align(s.Center), s.Justify(s.Center))
)

func Segmented(label string, selected *ui.Signal[int], labels []string, o SegmentedOptions) ui.Element {
	p := token.Of()
	seg := ui.SegmentedBase(selected)
	seg.Group.Key(keyOf(o.ID, label)).Style(segmentedShape, s.Background(p.Layer.Input), s.BorderColor(p.Border.Input)).Label(label)
	disable(seg.Group, o.Disabled)
	segment := s.Of(segmentShape, s.TextColor(p.Text.Secondary), s.Hover(s.Background(p.Control.Hover)),
		s.Checked(s.Background(p.Control.ToggleActive), s.TextColor(p.Text.Strong)))
	return seg.Group.Children(func() {
		for _, text := range labels {
			seg.Segment().Style(segment).Label(text).Children(func() {
				token.TextBody.WholeText(text).Style(s.SingleLine(true))
			})
		}
	})
}
