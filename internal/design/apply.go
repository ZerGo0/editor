package design

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type Appearance uint8

const (
	AppearanceSystem Appearance = iota
	AppearanceDark
	AppearanceLight
)

type Settings struct {
	Appearance         Appearance
	HighContrast       bool
	FollowHighContrast bool
	SystemAccent       bool
}

type look struct {
	dark, system, highContrast bool
	accent                     s.Color
}

func (l look) palette() *token.Palette { return token.For(l.dark, l.accent, l.highContrast) }

func Root(settings func() Settings, view func()) {
	c := ui.Current()
	current := ui.NewMemo(func() look { return lookOf(c, settings()) })
	ui.Watch(current.Get, func(l, _ look) {
		if l.system {
			c.SetThemes(token.For(false, l.accent, l.highContrast).Theme(), token.For(true, l.accent, l.highContrast).Theme())
		} else {
			c.SetTheme(l.palette().Theme())
		}
		c.DisableAnimations()
	})
	ui.DynamicOn(func() *token.Palette { return current.Get().palette() }, func(*token.Palette) { view() })
}

func lookOf(c *ui.Context, st Settings) look {
	l := look{system: st.Appearance == AppearanceSystem, highContrast: st.HighContrast, accent: s.Transparent}
	switch st.Appearance {
	case AppearanceDark:
		l.dark = true
	case AppearanceLight:
	default:
		l.dark = c.Theme().Dark
	}
	if st.SystemAccent || st.FollowHighContrast {
		prefs := c.Preferences()
		if st.SystemAccent {
			l.accent = prefs.Accent
		}
		l.highContrast = l.highContrast || st.FollowHighContrast && prefs.HighContrast
	}
	return l
}
