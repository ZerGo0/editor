package history

import (
	"testing"

	"github.com/ZerGo0/editor/internal/ghshared/ghtest"
	"github.com/ZerGo0/editor/internal/session"
	"github.com/egoist/mygo/ui"
)

const savedSplit = 333

func TestSplitRoundTripsThroughProjectState(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	e := newEnv(t)
	if got := e.ui.split.Peek(); got != listWidth {
		t.Fatalf("default split %v, want %v", got, listWidth)
	}
	e.ui.split.Set(savedSplit)
	h := ghtest.NewFakeHost(e.root, "")
	h.Project = session.NewMemento(e.host.ProjectState().Snapshot())
	if got := NewUI(h, e.store).split.Peek(); got != savedSplit {
		t.Fatalf("restored split %v, want %v", got, savedSplit)
	}
}
