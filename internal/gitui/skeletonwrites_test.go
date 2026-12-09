package gitui

import (
	"testing"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/egoist/mygo/ui"
)

func TestMergeSkeletonAndApplyWriteNoSignalInABody(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	r := &fakeRepo{
		status:   &git.Status{Branch: "main", OID: "a", Files: []git.FileStatus{{Path: "m.txt", Index: 'U', WorkTree: 'U', Conflict: true}}},
		versions: [3]string{"a\nb\nc\n", "a\nours\nc\n", "a\ntheirs\nc\nd\n"},
	}
	g, h := newFakeGit(t, r)
	g.openMergeTool("m.txt")
	tool := g.mergeTools["git-merge:m.txt"]
	tt := newTester(g, tool.view)
	tt.Frame()
	requireNoSignalWrites(t, tt)
	h.drain(t, func() bool { tt.Frame(); return tool.model != nil })
	tt.Frame()
	if err := tt.Click("Accept Right"); err != nil {
		t.Fatal(err)
	}
	tt.Frame()
	if err := tt.Click("Apply"); err != nil {
		t.Fatal(err)
	}
	h.drain(t, func() bool { tt.Frame(); _, open := g.mergeTools["git-merge:m.txt"]; return !open })
	requireNoSignalWrites(t, tt)
}
