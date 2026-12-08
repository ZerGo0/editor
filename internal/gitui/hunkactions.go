package gitui

import (
	"context"

	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	stageBlockLabel   = "Stage Block"
	revertBlockLabel  = "Revert Block"
	unstageBlockLabel = "Unstage Block"
)

type hunkOps struct {
	g      *Git
	src    diffSource
	d      *editor.DiffState
	live   func() bool
	reload func()
}

func (h *hunkOps) enabled() bool {
	switch h.src.kind {
	case diffWorkTree, diffStaged, diffHead:
		return true
	}
	return false
}

func (h *hunkOps) render(bar ui.Element, a *editor.DiffHunkActions) {
	busy := h.g.busy.Get() != ""
	// TODO(mygo 1.0): .Gap is an attribute now: put s.Gap(…) in the element's Style, given a signal or a function of the state
	bar.Gap(token.GapInline.Px()).Children(func() {
		switch h.src.kind {
		case diffWorkTree:
			if iconButton(stageBlockLabel, icons.Plus, busy) {
				h.apply(a.Hunk, false, true, false)
			}
			if iconButton(revertBlockLabel, icons.Undo, busy) {
				h.revert(a)
			}
		case diffStaged:
			if iconButton(unstageBlockLabel, icons.Minus, busy) {
				h.apply(a.Hunk, true, true, true)
			}
		case diffHead:
			if iconButton(revertBlockLabel, icons.Undo, busy) {
				h.revert(a)
			}
		}
	})
}

func (h *hunkOps) revert(a *editor.DiffHunkActions) {
	if h.live() {
		a.Revert()
		return
	}
	h.apply(a.Hunk, true, false, true)
}

func (h *hunkOps) apply(hunk editor.DiffHunk, contextFromNew, cached, reverse bool) {
	d := h.d
	if d == nil {
		return
	}
	patch := hunkPatch(h.src.path, d.Old.String(), d.New.String(), []editor.DiffHunk{hunk}, contextFromNew)
	if patch == nil {
		h.g.h.Notify("This change cannot be applied on its own.")
		return
	}
	h.g.doSimple("Apply Change", func(ctx context.Context, r repo) error {
		return r.Apply(ctx, patch, cached, reverse)
	}, h.reload)
}
