package design

import (
	"testing"

	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const rootTestSize = 100

func TestRootFollowsSettingsAndSystem(t *testing.T) {
	settings := ui.NewSignal(Settings{Appearance: AppearanceDark})
	var built []*token.Palette
	tt := ui.NewTester(func() {
		Root(settings.Get, func() { built = append(built, token.Of()) })
	}, rootTestSize, rootTestSize)
	step := func(name string, want *token.Palette) {
		t.Helper()
		tt.Frame()
		if last := built[len(built)-1]; last != want {
			t.Fatalf("%s: the view was made with %p, want %p", name, last, want)
		}
	}
	step("dark", token.Dark())
	settings.Set(Settings{Appearance: AppearanceLight})
	step("light", token.Light())
	settings.Set(Settings{Appearance: AppearanceLight, HighContrast: true})
	step("light high contrast", token.For(false, s.Transparent, true))
	settings.Set(Settings{Appearance: AppearanceSystem})
	step("system light", token.Light())
	tt.SetDark(true)
	step("system dark", token.Dark())
	if u := tt.Untracked(); len(u) > 0 {
		t.Errorf("Root reads signals untracked: %v", u)
	}
	builds := len(built)
	settings.Set(Settings{Appearance: AppearanceDark})
	tt.Frame()
	if len(built) != builds {
		t.Fatalf("the same palette made the view again: %d builds, want %d", len(built), builds)
	}
}
