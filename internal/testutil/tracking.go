package testutil

import (
	"testing"

	"github.com/egoist/mygo/ui"
)

func MustBeTracked(t *testing.T, tt *ui.Tester) {
	t.Helper()
	if u := tt.Untracked(); len(u) != 0 {
		t.Errorf("untracked reads: %v", u)
	}
}

func MustBeQuiet(t *testing.T, tt *ui.Tester) {
	t.Helper()
	MustBeTracked(t, tt)
	if o := tt.OwnedWrites(); len(o) != 0 {
		t.Errorf("signals written while a body, memo or effect ran: %v", o)
	}
}
