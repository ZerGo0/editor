package action

import (
	"testing"
	"time"

	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	menuFieldLabel = "Name"
	moreLabel      = "More"
	menuItemLabel  = "First"
	selectLabel    = "Pick"
	selectChoice   = "B"
	hoverSettle    = 2 * time.Second
)

type menuBed struct {
	tt   *ui.Tester
	text *ui.Signal[string]
	pick *ui.Signal[string]
}

func newMenuBed() *menuBed {
	b := &menuBed{text: ui.NewSignal(""), pick: ui.NewSignal("a")}
	b.tt = ui.NewTester(func() {
		ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
			ui.TextInputBase(b.text).Label(menuFieldLabel)
			MenuIconButton(icons.Filter, moreLabel, IconOptions{}, func(m *ui.Menu) {
				Item(m, menuItemLabel, ItemOptions{})
			})
			Select(selectLabel, b.pick, []Option[string]{{"a", "A"}, {"b", selectChoice}}, SelectOptions{})
		})
	}, 400, 300)
	return b
}

func center(r ui.Rect) ui.Point {
	return ui.Point{X: r.X + r.W/2, Y: r.Y + r.H/2}
}

func (b *menuBed) clickOn(t *testing.T, label string) {
	t.Helper()
	a, ok := b.tt.AccessNamed(label)
	if !ok {
		t.Fatalf("no %q", label)
	}
	b.tt.ClickAt(center(a.Bounds))
	b.tt.Frame()
}

func (b *menuBed) menuOpen() bool {
	_, ok := b.tt.AccessByRole(ui.RoleMenuItem, menuItemLabel)
	return ok
}

func (b *menuBed) focusedName() string {
	for _, a := range b.tt.AccessAll() {
		if a.Focused {
			return a.Name
		}
	}
	return ""
}

func TestPopoverMenuKeepsTheFocusWhereItWasAndReturnsIt(t *testing.T) {
	b := newMenuBed()
	b.clickOn(t, menuFieldLabel)
	b.clickOn(t, moreLabel)
	if !b.menuOpen() {
		t.Fatal("the menu did not open")
	}
	b.tt.Key(0, ui.KeyEscape)
	b.tt.Frame()
	if b.menuOpen() {
		t.Fatal("Escape left the menu open")
	}
	if got := b.focusedName(); got != menuFieldLabel {
		t.Fatalf("focus is on %q, want the field it was in", got)
	}
}

func TestPopoverMenuClosesWhenTheWindowDeactivates(t *testing.T) {
	b := newMenuBed()
	b.clickOn(t, moreLabel)
	if !b.menuOpen() {
		t.Fatal("the menu did not open")
	}
	b.tt.SetWindowActive(false)
	if b.menuOpen() {
		t.Fatal("the menu stayed open in an inactive window")
	}
}

func TestSelectClosesWhenTheWindowDeactivates(t *testing.T) {
	b := newMenuBed()
	b.clickOn(t, selectLabel)
	if _, ok := b.tt.AccessByRole(ui.RoleListItem, selectChoice); !ok {
		t.Fatal("the select did not open")
	}
	b.tt.SetWindowActive(false)
	if _, ok := b.tt.AccessByRole(ui.RoleListItem, selectChoice); ok {
		t.Fatal("the select stayed open in an inactive window")
	}
}

func TestPopoverMenuClosesOnAClickOutside(t *testing.T) {
	b := newMenuBed()
	b.clickOn(t, moreLabel)
	b.tt.ClickAt(ui.Point{X: 5, Y: 290})
	b.tt.Frame()
	if b.menuOpen() {
		t.Fatal("a click outside left the menu open")
	}
}

func TestOpeningAMenuClosesTheTooltip(t *testing.T) {
	b := newMenuBed()
	more, _ := b.tt.AccessNamed(moreLabel)
	at := center(more.Bounds)
	b.tt.MoveTo(at)
	b.tt.Advance(hoverSettle)
	if _, ok := b.tt.AccessByRole(ui.RoleTooltip, moreLabel); !ok {
		t.Fatal("hovering the button showed no tooltip")
	}
	b.tt.ClickAt(at)
	b.tt.Frame()
	if _, ok := b.tt.AccessByRole(ui.RoleTooltip, moreLabel); ok {
		t.Fatal("the tooltip stayed under the open menu")
	}
}
