package gitui

import (
	"fmt"
	"path/filepath"

	"github.com/ZerGo0/editor/internal/design/chrome"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
)

const (
	checkoutCommand     = "git.checkout"
	providerLabel       = "Git"
	checkoutHint        = "Checkout Branch/Tag..."
	syncingHint         = "Synchronizing Changes..."
	committingHint      = "Committing Changes..."
	publishBranchHint   = "Publish Branch"
	synchronizeHint     = "Synchronize Changes"
	rebasingSuffix      = " (Rebasing)"
	workingChangesMark  = "*"
	stagedChangesMark   = "+"
	operationInProgress = "!"
)

func (g *Git) StatusItems() {
	ui.Dynamic(g.statusItems)
}

func (g *Git) statusItems() {
	ready := g.ready() && g.status() != nil
	if ready {
		if st := g.opState(); st.Kind != git.StateNone {
			title := opTitle(st)
			chrome.StatusItem(title, chrome.StatusOptions{Icon: icons.Warning, Label: "Git Operation: " + title, Tooltip: "Git Operation " + title, Tone: token.ToneWarning, Menu: g.operationMenu, ID: "git-op"})
		}
		g.branchItem()
	}
	if t := g.currentTask(); t != nil {
		if g.syncRunning() {
			g.syncItem()
		} else {
			chrome.StatusItem(t.statusText(), chrome.StatusOptions{Busy: true, Tooltip: t.label(), ID: "git-sync"})
		}
		if t.cancelable {
			chrome.StatusItem("", chrome.StatusOptions{Icon: icons.Close, Tooltip: t.cancelLabel(), Command: cancelCommand, ID: "git-cancel"})
		}
		return
	}
	if ready {
		g.syncItem()
	}
}

func (g *Git) branchItem() {
	label := g.statusLabel()
	hint, inert := checkoutHint, false
	switch {
	case g.busy.Get() == commitLabel:
		hint, inert = committingHint, true
	case g.syncRunning():
		hint, inert = syncingHint, true
	}
	tip := g.statusTooltip(label + ", " + hint)
	icon := icons.GitBranch
	if g.status().Detached {
		icon = icons.Commit
	}
	o := chrome.StatusOptions{Icon: icon, Label: tip, Tooltip: tip, ID: "git-branch"}
	if !inert {
		o.OnClick = func() { g.Run(checkoutCommand) }
	}
	chrome.StatusItem(label, o)
}

func (g *Git) syncItem() {
	st := g.status()
	if !g.settings.Get().EnableStatusBarSync || len(g.remoteList()) == 0 || st == nil {
		return
	}
	o := chrome.StatusOptions{Icon: icons.Refresh, ID: "git-sync"}
	text, tip := "", ""
	switch {
	case st.Branch == "" || st.OID == "":
	case st.Upstream != "":
		text, tip = g.syncStatusText(st), g.syncTooltip()
		o.OnClick = g.syncChanges
	default:
		o.Icon, tip, o.OnClick = icons.CloudUpload, publishBranchHint, g.publish
	}
	switch {
	case g.syncRunning():
		o.Busy, tip, o.OnClick = true, syncingHint, nil
	case g.busy.Get() == commitLabel:
		tip, o.OnClick = committingHint, nil
	}
	o.Tooltip = g.statusTooltip(tip)
	o.Label = o.Tooltip
	chrome.StatusItem(text, o)
}

func (g *Git) statusTooltip(tip string) string {
	label := filepath.Base(g.h.RootDir()) + " (" + providerLabel + ")"
	if tip == "" {
		return label
	}
	return label + " - " + tip
}

func (g *Git) statusLabel() string {
	st := g.status()
	label := g.headLabel()
	if len(st.Unstaged())+len(st.Untracked()) > 0 {
		label += workingChangesMark
	}
	if len(st.Staged()) > 0 {
		label += stagedChangesMark
	}
	if g.merging() || g.rebasing() {
		label += operationInProgress
	}
	if g.rebasing() {
		label += rebasingSuffix
	}
	return label
}

func (g *Git) syncRunning() bool {
	return g.taskNamed(pushTitle) != nil || g.taskNamed(pullTitle) != nil || g.taskNamed(syncTitle) != nil
}

func (g *Git) syncStatusText(st *git.Status) string {
	switch {
	case st.Ahead == 0 && st.Behind == 0:
		return ""
	case g.readOnlyRemote(g.upstreamTarget().remote):
		return fmt.Sprintf("%d↓", st.Behind)
	}
	return fmt.Sprintf("%d↓ %d↑", st.Behind, st.Ahead)
}

func (g *Git) syncTooltip() string {
	st := g.status()
	t := g.upstreamTarget()
	switch {
	case st.Ahead == 0 && st.Behind == 0:
		return synchronizeHint
	case st.Ahead == 0 || g.readOnlyRemote(t.remote):
		return fmt.Sprintf("Pull %d commits from %s/%s", st.Behind, t.remote, t.branch)
	case st.Behind == 0:
		return fmt.Sprintf("Push %d commits to %s/%s", st.Ahead, t.remote, t.branch)
	}
	return fmt.Sprintf("Pull %d and push %d commits between %s/%s", st.Behind, st.Ahead, t.remote, t.branch)
}

func (g *Git) operationMenu(m *ui.Menu) {
	busy := g.busy.Get() != ""
	conflicts := g.conflictCount()
	m.Item("Resolve Conflicts...").Disabled(conflicts == 0).OnClick(func() {
		g.openConflicts()
	})
	m.Item("Continue").Disabled(busy || conflicts > 0).OnClick(func() {
		g.continueOp()
	})
	m.Item("Skip").Disabled(busy || g.opState().Kind == git.StateMerging).OnClick(func() {
		g.skipOp()
	})
	m.Item("Abort").Danger().Disabled(busy).OnClick(func() {
		g.abortOp()
	})
}
