package gitui

import (
	"fmt"
	"runtime"
	"strings"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/plural"
	"github.com/egoist/mygo/ui"
)

const (
	messageMinLines     = 1
	messageMaxLines     = 10
	messageHistoryLimit = 20
	macCommitKeys       = "\u2318Enter"
	otherCommitKeys     = "Ctrl+Enter"
	darwin              = "darwin"
	commitLabel         = "Commit"
	amendLabel          = "Commit (Amend)"
	commitPushLabel     = "Commit & Push"
	commitSyncLabel     = "Commit & Sync"
	continueLabel       = "Continue"
	publishLabel        = "Publish Branch"
	syncChangesTitle    = "Sync Changes"
	commitActionsLabel  = "More Actions..."
)

type commitState struct {
	message      string
	history      []string
	recall       int
	draft        string
	post         postCommand
	handle       ui.Handle
	focus        bool
	requested    bool
	templateUsed string
}

func commitKeys() string {
	if runtime.GOOS == darwin {
		return macCommitKeys
	}
	return otherCommitKeys
}

func (g *Git) messagePlaceholder() string {
	st := g.snap.status
	if st == nil || !st.Detached && st.Branch == "" {
		return fmt.Sprintf("Message (%s to commit)", commitKeys())
	}
	return fmt.Sprintf("Message (%s to commit on \"%s\")", commitKeys(), g.headLabel())
}

func (g *Git) commitBox(c *ui.Context) {
	g.applyTemplate()
	design.ViewBody(c, func() {
		in := field.TextArea(c, "Commit Message", &g.commit.message, field.AreaOptions{
			Placeholder: g.messagePlaceholder(),
			MinLines:    messageMinLines,
			MaxLines:    messageMaxLines,
			ID:          "message",
		})
		if !token.Of(c).IsSkeleton() {
			g.bindMessage(in)
		}
		g.actionButton(c, g.snap.status)
	}).Shrink(0)
	if g.commit.requested {
		g.commit.requested = false
		g.startCommit(commitOpts{})
	}
}

func (g *Git) bindMessage(in ui.Element) {
	start, end := in.TextSelection()
	first := start == 0 && end == 0
	last := start == end && end == len([]rune(g.commit.message))
	in.Bind(&g.commit.handle).OnTextKey(func(k ui.TextKey) bool {
		switch {
		case k.Key == ui.KeyEnter && k.Mods == ui.Cmd:
			g.commit.requested = true
			return true
		case k.Key == ui.KeyUp && (k.Mods == ui.Alt || k.Mods == 0 && first):
			return g.recallMessage(k, 1)
		case k.Key == ui.KeyDown && (k.Mods == ui.Alt || k.Mods == 0 && last):
			return g.recallMessage(k, -1)
		}
		return false
	})
	if g.commit.focus {
		g.commit.focus = false
		g.commit.handle.Focus()
	}
}

func (g *Git) recallMessage(k ui.TextKey, step int) bool {
	i := g.commit.recall + step
	if i < 0 || i > len(g.commit.history) {
		return false
	}
	if g.commit.recall == 0 {
		g.commit.draft = k.Text()
	}
	g.commit.recall = i
	text := g.commit.draft
	if i > 0 {
		text = g.commit.history[i-1]
	}
	k.SetText(text)
	return true
}

func (g *Git) hasChangesToCommit(st *git.Status) bool {
	s := g.settings
	n := len(st.Staged())
	switch {
	case s.SmartCommit && s.SmartCommitTracked:
		n += len(st.Unstaged())
	case s.SmartCommit || s.SuggestSmartCommit:
		n += workingChanges(st)
	}
	return n > 0
}

func (g *Git) actionButton(c *ui.Context, st *git.Status) {
	if st == nil {
		return
	}
	committing := g.busy == commitLabel
	inOp := committing || g.merging() || g.rebasing()
	switch {
	case g.hasChangesToCommit(st):
		g.commitButton(c, st, committing)
	case !inOp && !st.Detached && st.Branch != "" && st.Upstream == "":
		g.publishButton(c, st)
	case !inOp && st.Upstream != "" && (st.Ahead > 0 || st.Behind > 0):
		g.syncButton(c, st)
	default:
		g.commitButton(c, st, committing)
	}
}

func (g *Git) commitButton(c *ui.Context, st *git.Status, committing bool) {
	resolved := (g.merging() || g.rebasing()) && len(st.Conflicted()) == 0
	enabled := (g.hasChangesToCommit(st) || resolved) && !committing && g.busy == ""
	label, icon, tooltip := commitLabel, icons.Check, progressText(committing, "Commit Changes", "Committing Changes...")
	opts := commitOpts{post: postNone}
	switch {
	case g.merging() || g.rebasing():
		kind := "Merge"
		if g.rebasing() {
			kind = "Rebase"
		}
		label, tooltip = continueLabel, progressText(committing, "Continue "+kind, "Continuing "+kind+"...")
	case st.Detached || st.Branch == "":
	default:
		opts.post = g.primaryPost()
		label, icon, tooltip = g.postCommitButton(opts.post, st.Branch, committing)
		o := action.SplitOptions{Variant: action.Primary, Wide: true, ID: "commit", Icon: icon, Tooltip: tooltip, Keys: commitKeys(),
			Disabled: !enabled, MenuLabel: commitActionsLabel, Menu: g.commitButtonMenu}
		if action.SplitButton(c, label, o).Clicked() && enabled {
			g.startCommit(opts)
		}
		return
	}
	o := action.ButtonOptions{Variant: action.Primary, ID: "commit", Icon: icon, Tooltip: tooltip, Keys: commitKeys(), Disabled: !enabled}
	if action.Button(c, label, o).FillWidth().Clicked() && enabled {
		g.startCommit(opts)
	}
}

func progressText(running bool, idle, busy string) string {
	if running {
		return busy
	}
	return idle
}

func (g *Git) postCommitButton(post postCommand, branch string, committing bool) (string, *ui.SVG, string) {
	switch post {
	case postPush:
		return commitPushLabel, icons.Push, progressText(committing, "Commit & Push Changes", "Committing & Pushing Changes...")
	case postSync:
		return commitSyncLabel, icons.Refresh, progressText(committing, "Commit & Sync Changes", "Committing & Synchronizing Changes...")
	}
	return commitLabel, icons.Check, progressText(committing, fmt.Sprintf("Commit Changes on \"%s\"", branch), "Committing Changes...")
}

func (g *Git) commitButtonMenu(m *ui.Menu) {
	items := [][]struct {
		label string
		opts  commitOpts
	}{
		{{commitLabel, commitOpts{post: postNone}}, {amendLabel, commitOpts{amend: true}}},
		{{commitPushLabel, commitOpts{post: postPush}}, {commitSyncLabel, commitOpts{post: postSync}}},
	}
	for i, group := range items {
		if i > 0 {
			m.Separator()
		}
		for _, it := range group {
			if m.Item(it.label).Chosen() {
				g.startCommit(it.opts)
			}
		}
	}
}

func (g *Git) publishButton(c *ui.Context, st *git.Status) {
	tooltip := fmt.Sprintf("Publish Branch \"%s\"", st.Branch)
	if g.syncRunning() {
		tooltip = fmt.Sprintf("Publishing Branch \"%s\"...", st.Branch)
	}
	o := action.ButtonOptions{Variant: action.Primary, ID: "commit", Icon: icons.CloudUpload, Disabled: g.busy != "", Tooltip: tooltip}
	if action.Button(c, publishLabel, o).FillWidth().Clicked() && !o.Disabled {
		g.publish()
	}
}

func (g *Git) syncButton(c *ui.Context, st *git.Status) {
	tooltip := g.syncTooltip()
	if g.syncRunning() {
		tooltip = syncingHint
	}
	o := action.ButtonOptions{Variant: action.Primary, ID: "commit", Icon: icons.Refresh, Disabled: g.busy != "", Tooltip: tooltip}
	if action.Button(c, syncChangesTitle+" "+syncLabel(st.Ahead, st.Behind), o).FillWidth().Clicked() && !o.Disabled {
		g.syncChanges()
	}
}

func (g *Git) focusCommit() {
	g.commit.focus = true
}

func (g *Git) FocusCommitMessage() bool {
	if !g.ready() || g.snap.status == nil {
		return false
	}
	g.focusCommit()
	return true
}

func (g *Git) conflictCount() int {
	if g.snap.status == nil {
		return 0
	}
	return len(g.snap.status.Conflicted())
}

func (g *Git) rememberMessage(msg string) {
	msg = strings.TrimSpace(msg)
	if msg == "" {
		return
	}
	history := []string{msg}
	for _, m := range g.commit.history {
		if m != msg && len(history) < messageHistoryLimit {
			history = append(history, m)
		}
	}
	g.commit.history, g.commit.recall = history, 0
}

func opTitle(st git.RepoState) string {
	var b strings.Builder
	switch st.Kind {
	case git.StateMerging:
		b.WriteString("Merging")
	case git.StateRebasing, git.StateRebaseInteractive:
		b.WriteString("Rebasing")
		if st.Head != "" {
			b.WriteString(" " + st.Head)
		}
	case git.StateCherryPicking:
		b.WriteString("Cherry-picking")
	case git.StateReverting:
		b.WriteString("Reverting")
	case git.StateBisecting:
		b.WriteString("Bisecting")
	}
	if st.Head != "" && st.Kind != git.StateRebasing && st.Kind != git.StateRebaseInteractive && st.Kind != git.StateBisecting {
		b.WriteString(" " + shortHash(st.Head))
	}
	if st.Total > 0 {
		fmt.Fprintf(&b, " (%d/%d)", st.Step, st.Total)
	}
	return b.String()
}

func (g *Git) operationBanner(c *ui.Context) {
	st := g.snap.op
	if st.Kind == git.StateNone {
		return
	}
	inset := token.PadView.Px() - token.PadNoticeX.Px()
	ui.Column(c).FillWidth().Shrink(0).Padding(token.GapStack.Px(), inset, token.Space0.Px(), inset).Children(func() {
		g.operationCard(c, st)
	})
}

func (g *Git) operationCard(c *ui.Context, st git.RepoState) {
	p := token.Of(c)
	conflicts := g.conflictCount()
	busy := g.busy != ""
	title := opTitle(st)
	ui.Column(c).FillWidth().Padding(token.PadNoticeY.Px(), token.PadNoticeX.Px()).Gap(token.GapStack.Px()).Radius(token.RadiusCard.Px()).
		Background(p.Severity.WarningBackground).Border(token.BorderWidth.Px(), p.Severity.WarningBorder).
		Role(ui.RoleStatus).Label(title).Children(func() {
		ui.Row(c).FillWidth().Gap(token.GapInline.Px()).AlignItems(ui.Center).Children(func() {
			ui.Icon(c, icons.Warning).Size(token.IconSize.Px(), token.IconSize.Px()).TextColor(p.Severity.Warning).Shrink(0).AccessHidden(true)
			token.TextStrong.Apply(ui.Text(c, title)).TextColor(p.Text.Primary).SingleLine().Grow(1).Shrink(1).MinWidth(0).Tooltip(title).AccessHidden(true)
			action.MenuIconButton(c, icons.More, "Operation Actions", action.IconOptions{}, func(m *ui.Menu) {
				if st.Kind != git.StateBisecting && m.Item("Continue").Disabled(conflicts > 0 || busy).Chosen() {
					g.continueOp()
				}
				if st.Kind != git.StateMerging && st.Kind != git.StateBisecting && m.Item("Skip").Disabled(busy).Chosen() {
					g.skipOp()
				}
				if m.Item("Abort").Danger().Disabled(busy).Chosen() {
					g.abortOp()
				}
			})
		})
		if conflicts > 0 {
			ui.Row(c).FillWidth().Height(token.IconSize.Px()).AlignItems(ui.Center).Children(func() {
				secondary(c, plural.Count(conflicts, "conflicted file", "conflicted files"))
			})
		}
		switch {
		case conflicts > 0:
			if smallButton(c, "Resolve Conflicts", false) {
				g.openConflicts()
			}
		case st.Kind != git.StateBisecting:
			if smallButton(c, "Continue", busy) {
				g.continueOp()
			}
		}
	})
}
