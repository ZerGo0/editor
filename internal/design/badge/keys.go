package badge

import (
	"strings"

	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	modifierGlyphs = "⌘⇧⌥⌃"
	controlGlyph   = "⌃"
)

var (
	keysShape  = s.Of(s.Gap(token.GapInline.Px()), s.Align(s.Center), s.NoShrink(true))
	chordShape = s.Of(s.Gap(token.GapTight.Px()), s.Align(s.Center))
	capShape   = s.Of(s.Height(token.KeyCapHeight.Px()), s.MinWidth(token.KeyCapMinWidth.Px()), s.Padding(0, token.PadKeyX.Px()), s.Radius(token.RadiusControl.Px()),
		s.Align(s.Center), s.Justify(s.Center), s.BorderWidth(token.BorderWidth.Px(), token.BorderWidth.Px(), token.KeyCapBottomWidth.Px(), token.BorderWidth.Px()))
)

func KeyCaps(keys string) [][]string {
	var chords [][]string
	for _, chord := range strings.Fields(keys) {
		var caps []string
		rest := []rune(chord)
		for len(rest) > 1 && strings.ContainsRune(modifierGlyphs, rest[0]) {
			caps = append(caps, string(rest[0]))
			rest = rest[1:]
		}
		caps = append(caps, string(rest))
		chords = append(chords, caps)
	}
	return chords
}

func Keys(keys string) ui.Element {
	p := token.Of()
	return ui.Row().Style(keysShape).Label(keys).Children(func() {
		for _, chord := range KeyCaps(keys) {
			ui.Row().Style(chordShape).AccessHidden(true).Children(func() {
				for _, k := range chord {
					ui.Row().Style(capShape, s.Background(p.Key.Background), s.BorderColor(p.Key.Border)).Children(func() {
						glyph := token.TextCaption.WholeText
						if k == controlGlyph {
							glyph = token.TextCaption.WholeGlyphDropped
						}
						glyph(k).Style(s.TextColor(p.Key.Text), s.SingleLine(true))
					})
				}
			})
		}
	})
}
