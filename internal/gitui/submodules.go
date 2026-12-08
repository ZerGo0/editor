package gitui

import (
	"context"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/dialog"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type submoduleState struct {
	listState[git.Submodule]
}

type submoduleKind int

const (
	submoduleFailed submoduleKind = iota
	submoduleLoading
	submoduleEmpty
	submoduleShown
)

func newSubmoduleState() submoduleState {
	return submoduleState{listState: newListState[git.Submodule](false)}
}

func (s *submoduleState) kind() submoduleKind {
	switch {
	case s.err.Get() != nil:
		return submoduleFailed
	case s.loading.Get() && s.items.Get() == nil:
		return submoduleLoading
	case len(s.items.Get()) == 0:
		return submoduleEmpty
	}
	return submoduleShown
}

const submoduleClean byte = ' '

func submoduleStatus(code byte) string {
	switch code {
	case '-':
		return "Not initialized"
	case '+':
		return "Other commit checked out"
	case 'U':
		return "Merge conflicts"
	}
	return "Up to date"
}

func (g *Git) openSubmodules() {
	if !g.ready() {
		return
	}
	g.submodules.reopen()
	g.loadSubmodules()
}

func (g *Git) loadSubmodules() {
	s := &g.submodules
	gen, r := s.begin(), g.repo
	applog.Go(func() {
		items, err := r.Submodules(g.ctx)
		g.post(func() { s.apply(gen, items, err) })
	})
}

func (g *Git) submodulesDialog() {
	s := &g.submodules
	g.closeWhenUnavailable(s.open)
	modal(s.open, "Submodules", token.DialogWidth, func() {
		ui.DynamicOn(s.kind, func(k submoduleKind) {
			switch k {
			case submoduleFailed:
				errorState("Cannot list the submodules", s.err.Peek(), g.loadSubmodules)
			case submoduleLoading:
				boxedSkeleton("Loading submodules", func(i int) list.Item {
					return submoduleItem(git.Submodule{Path: placeholderPath(i), OID: placeholderOID(i), Status: submoduleClean})
				})
			case submoduleEmpty:
				emptyState("No submodules", "This repository has no submodules.")
			default:
				boxedList(s.rows, listRowKey[git.Submodule],
					list.ViewOptions[listRow[git.Submodule], int]{Label: "Submodules", Select: s.selected, RowLabel: func(r listRow[git.Submodule]) string { return r.Item.Path }},
					func(r listRow[git.Submodule]) list.Item { return submoduleItem(r.Item) })
			}
		})
		dialog.Actions(func() {
			button("Update", func() bool { return len(s.items.Get()) == 0 || g.isBusy() }, g.updateSubmodules)
			design.Spacer()
			button("Close", nil, func() { s.open.Set(false) })
		})
	})
}

func (g *Git) updateSubmodules() {
	g.do(op{
		title:   "Update Submodules",
		banner:  true,
		network: true,
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			return git.OpResult{}, r.UpdateSubmodules(ctx, true, true)
		},
		done: func(git.OpResult) {
			g.h.Notify("Updated the submodules")
			g.loadSubmodules()
		},
	})
}

func submoduleItem(m git.Submodule) list.Item {
	it := list.Item{Label: m.Path, Icon: icons.Folder, Description: shortHash(m.OID)}
	status := submoduleStatus(m.Status)
	it.Trailing = func() {
		if m.Status != submoduleClean && m.Status != 0 {
			badge.Tag(status, badge.TagOptions{Tone: token.ToneWarning})
			return
		}
		secondary(status).Style(style.SingleLine(true))
	}
	return it
}
