package gitui

import (
	"context"

	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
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
	bar.Style(s.Gap(token.GapInline.Px())).Children(func() {
		switch h.src.kind {
		case diffWorkTree:
			iconButton(stageBlockLabel, icons.Plus, h.g.isBusy, func() { h.apply(a.Hunk, false, true, false) })
			iconButton(revertBlockLabel, icons.Undo, h.g.isBusy, func() { h.revert(a) })
		case diffStaged:
			iconButton(unstageBlockLabel, icons.Minus, h.g.isBusy, func() { h.apply(a.Hunk, true, true, true) })
		case diffHead:
			iconButton(revertBlockLabel, icons.Undo, h.g.isBusy, func() { h.revert(a) })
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
