package badge

import (
	"strings"
	"unicode"

	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	initialsScale = 0.42
	maxInitials   = 2
)

func Initials(name string) string {
	var out []rune
	for _, word := range strings.FieldsFunc(name, func(r rune) bool { return !unicode.IsLetter(r) && !unicode.IsDigit(r) }) {
		out = append(out, unicode.ToUpper([]rune(word)[0]))
		if len(out) == maxInitials {
			break
		}
	}
	return string(out)
}

func Avatar(name string, size token.Size) ui.Element {
	p := token.Of()
	px := size.Px()
	if px <= 0 {
		px = token.AvatarSize.Px()
	}
	return ui.Box().Style(s.Width(px), s.Height(px), s.Radius(token.RadiusPill.Px()), s.Background(p.AvatarColor(name)), s.Align(s.Center), s.Justify(s.Center), s.NoShrink(true)).
		Role(ui.RoleImage).Label(name).Children(func() {
		ui.Text(Initials(name)).Style(s.FontSize(px*initialsScale), s.FontWeight(s.Weight(token.WeightSemibold)), s.TextColor(p.OnAvatar), s.SingleLine(true)).AccessHidden(true)
	})
}
