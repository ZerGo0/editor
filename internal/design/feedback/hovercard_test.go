package feedback

import (
	"testing"
	"time"

	"github.com/egoist/mygo/ui"
)

const (
	testWidth    = 400
	testHeight   = 300
	pastTipDelay = time.Second
)

func TestHoverCardHiddenUntilHover(t *testing.T) {
	tt := ui.NewTester(func() {
		row := ui.Text("Fix layout")
		HoverCard(row, "Shows the commit details", func() { ui.Text("Ada Lovelace") })
	}, testWidth, testHeight)
	row, ok := tt.Find("Fix layout")
	if !ok {
		t.Fatalf("texts = %v", tt.Texts())
	}
	if tt.HasText("Ada Lovelace") {
		t.Fatal("hover card shows without hover or focus")
	}
	tt.MoveTo(ui.Point{X: row.X + row.W/2, Y: row.Y + row.H/2})
	tt.Advance(pastTipDelay)
	card, ok := tt.Find("Ada Lovelace")
	if !ok {
		t.Fatalf("hover card does not show on hover: %v", tt.Texts())
	}
	if card.X < row.X+row.W || card.Y < row.Y {
		t.Fatalf("card at %v is not beside the row at %v", card, row)
	}
}
