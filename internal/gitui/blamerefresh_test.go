package gitui

import (
	"testing"
	"time"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/egoist/mygo/ui/editor"
)

func TestBlameFollowsTheFileAfterItsTextChanged(t *testing.T) {
	t.Parallel()
	r := &fakeRepo{
		status: &git.Status{Branch: "main", OID: "a"},
		blame:  []git.BlameLine{{Line: 1, Summary: "Old", OID: "0123456789", Author: "Ada", Time: time.Now()}},
	}
	g, h := newFakeGit(t, r)
	abs := g.paths.abs("a.go")
	st := &editor.State{Buffer: editor.NewBuffer("package a\n")}
	g.Annotate(abs, st)
	h.drain(t, func() bool { return len(g.blames[abs].lines) == 1 })
	r.mu.Lock()
	r.blame = []git.BlameLine{{Line: 1, Summary: "New", OID: "9876543210", Author: "Bob", Time: time.Now()}}
	r.mu.Unlock()
	st.Buffer.Reset("package b\n")
	g.applySnapshot(g.snap.Peek())
	h.drain(t, func() bool { return g.blames[abs].lines[0].Summary == "New" })
}
