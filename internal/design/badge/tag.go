package badge

import (
	"cmp"
	"math"
	"strconv"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type TagOptions struct {
	Tone     token.Tone
	Icon     *ui.SVG
	Tooltip  string
	Hex      string
	MaxWidth float32
}

const (
	hexLength   = 6
	hexBase     = 16
	hexByteBits = 8
	rgbBits     = 24
	byteMask    = 0xff
)

var tagShape = s.Of(s.Height(token.TagHeight.Px()), s.Padding(0, token.PadChipX.Px()), s.Gap(token.GapInline.Px()), s.Align(s.Center), s.NoShrink(true),
	s.Radius(token.RadiusPill.Px()), s.BorderWidth(token.BorderWidth.Px()))

var tagIconShape = s.Of(s.Width(token.IconSizeGlyph.Px()), s.Height(token.IconSizeGlyph.Px()))

func hexColor(hex string) (s.Color, bool) {
	if len(hex) != hexLength {
		return s.Color{}, false
	}
	v, err := strconv.ParseUint(hex, hexBase, rgbBits)
	if err != nil {
		return s.Color{}, false
	}
	return s.RGB(uint8(v>>(2*hexByteBits)&byteMask), uint8(v>>hexByteBits&byteMask), uint8(v&byteMask)), true
}

func tagMax(o TagOptions) float32 {
	if o.MaxWidth > 0 {
		return o.MaxWidth
	}
	return token.TagMaxWidth.Px()
}

func tagChrome(o TagOptions, text string) float32 {
	chrome := 2 * (token.PadChipX.Px() + token.BorderWidth.Px())
	if o.Icon != nil {
		chrome += token.IconSizeGlyph.Px()
		if text != "" {
			chrome += token.GapInline.Px()
		}
	}
	return chrome
}

func TagWidth(text string, o TagOptions) float32 {
	chrome := tagChrome(o, text)
	if text == "" {
		return chrome
	}
	w := ui.ShapeText(text, token.TextCaption.Attr(), 0).Width
	return min(chrome+float32(math.Ceil(float64(w))), tagMax(o))
}

func Tag(text string, o TagOptions) ui.Element {
	p := token.Of()
	tint := p.Tone(o.Tone)
	if c, ok := hexColor(o.Hex); ok {
		tint = c
	}
	el := ui.Row().Style(tagShape, s.MaxWidth(tagMax(o)), s.Background(tint.Alpha(token.OpacityTintFill.Value())), s.BorderColor(tint.Alpha(token.OpacityTintBorder.Value()))).Label(cmp.Or(text, o.Tooltip))
	room := tagMax(o) - tagChrome(o, text)
	cut := false
	el.Children(func() {
		if o.Icon != nil {
			ui.Icon(o.Icon).Style(tagIconShape, s.TextColor(p.Text.Primary)).AccessHidden(true)
		}
		if text == "" {
			return
		}
		var label ui.Element
		label, cut = token.TextCaption.WholeTextMax(text, room)
		label.Style(s.TextColor(p.Text.Primary)).AccessHidden(true)
	})
	switch {
	case o.Tooltip != "":
		action.Tooltip(el, o.Tooltip)
	case cut:
		action.Tooltip(el, text)
	}
	return el
}
