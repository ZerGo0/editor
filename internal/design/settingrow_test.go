package design

import (
	"testing"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	rowTestWidth    = 400
	rowTestHeight   = 300
	rowTestViewport = 80
	rowTestOffset   = 50
)

func TestSettingRowShowsWholeRowOnFocus(t *testing.T) {
	menu := func(m *ui.Menu) { m.Item("Reset Setting") }
	tt := ui.NewTester(func() {
		ui.ScrollView().Style(s.Height(rowTestViewport), s.Width(s.Fill)).Children(func() {
			ui.Box().Style(s.Height(rowTestOffset))
			SettingRow("Tab Size", "The number of spaces a tab is equal to.", SettingOptions{Menu: menu}, func() {
				ui.Button("Control")
			})
		})
	}, rowTestWidth, rowTestHeight)
	tt.Key(0, ui.KeyTab)
	tt.Frame()
	gear, _ := tt.AccessNamed(settingMenuLabel + "Tab Size")
	tt.Key(0, ui.KeyTab)
	tt.Frame()
	if !tt.Focused("Control") {
		t.Fatal("Tab does not reach the control after the gear")
	}
	if u := tt.Untracked(); len(u) > 0 {
		t.Errorf("setting row reads signals untracked in its view: %v", u)
	}
	control, _ := tt.AccessNamed("Control")
	if control.Bounds.Y <= gear.Bounds.Y {
		t.Fatalf("gear at %+v, then control at %+v: the row scrolled between its own controls", gear.Bounds, control.Bounds)
	}
}
