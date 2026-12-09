package gitui

import (
	"fmt"
	"runtime"
	"strings"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/plural"
	"github.com/egoist/mygo/style"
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
	message      *ui.Signal[string]
	post         *ui.Signal[postCommand]
	history      []string
	recall       int
	draft        string
	templateUsed string
	field        ui.Element
	mounted      bool
	wantFocus    bool
}

func newCommitState() commitState {
	return commitState{message: ui.NewSignal(""), post: ui.NewSignal(postDefault)}
}

func commitKeys() string {
	if runtime.GOOS == darwin {
		return macCommitKeys
	}
	return otherCommitKeys
}

func (g *Git) messagePlaceholder() string {
	st := g.status()
	if st == nil || !st.Detached && st.Branch == "" {
		return fmt.Sprintf("Message (%s to commit)", commitKeys())
	}
	return fmt.Sprintf("Message (%s to commit on \"%s\")", commitKeys(), g.headLabel())
}

func (g *Git) commitBox() {
	skeleton := token.Of().IsSkeleton()
	ui.Watch(g.templateText, func(string, string) { g.applyTemplate() })
	design.ViewBody(func() {
		ui.DynamicOn(g.messagePlaceholder, func(placeholder string) {
			in := field.TextArea("Commit Message", g.commit.message, field.AreaOptions{
				Placeholder: placeholder,
				MinLines:    messageMinLines,
				MaxLines:    messageMaxLines,
				ID:          "message",
			})
			if !skeleton {
				g.bindMessage(in)
			}
		})
		ui.DynamicOn(g.commitAction, g.commitControl)
	}).Style(style.Shrink(0))
}

func (g *Git) bindMessage(in *ui.TextAreaElement) {
	s := &g.commit
	in.OnTextKey(func(k ui.TextKey) bool {
		start, end := in.TextSelection()
		first := start == 0 && end == 0
		last := start == end && end == len([]rune(k.Text()))
		switch {
		case k.Key == ui.KeyEnter && k.Mods == ui.Cmd:
			g.startCommit(commitOpts{})
			return true
		case k.Key == ui.KeyUp && (k.Mods == ui.Alt || k.Mods == 0 && first):
			return g.recallMessage(k, 1)
		case k.Key == ui.KeyDown && (k.Mods == ui.Alt || k.Mods == 0 && last):
			return g.recallMessage(k, -1)
		}
		return false
	}).Ref(&s.field)
	s.mounted = true
	ui.OnCleanup(func() { s.mounted = false })
	if s.wantFocus {
		s.wantFocus = false
		s.field.AutoFocus()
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
	s := g.settings.Get()
	n := st.CountStaged()
	switch {
	case s.SmartCommit && s.SmartCommitTracked:
		n += st.CountUnstaged()
	case s.SmartCommit || s.SuggestSmartCommit:
		n += workingChanges(st)
	}
	return n > 0
}

type commitKind int

const (
	commitHidden commitKind = iota
	commitPlain
	commitSplit
	commitPublish
	commitSync
)

type commitModel struct {
	kind    commitKind
	label   string
	icon    *ui.SVG
	tooltip string
	post    postCommand
}

func (g *Git) commitAction() commitModel {
	st := g.status()
	if st == nil {
		return commitModel{}
	}
	committing := g.busy.Get() == commitLabel
	inOp := committing || g.merging() || g.rebasing()
	switch {
	case g.hasChangesToCommit(st):
		return g.commitModelOf(st, committing)
	case !inOp && !st.Detached && st.Branch != "" && st.Upstream == "":
		return g.publishModel(st)
	case !inOp && st.Upstream != "" && (st.Ahead > 0 || st.Behind > 0):
		return g.syncModel(st)
	}
	return g.commitModelOf(st, committing)
}

func (g *Git) commitModelOf(st *git.Status, committing bool) commitModel {
	m := commitModel{kind: commitPlain, label: commitLabel, icon: icons.Check, tooltip: progressText(committing, "Commit Changes", "Committing Changes...")}
	switch {
	case g.merging() || g.rebasing():
		kind := "Merge"
		if g.rebasing() {
			kind = "Rebase"
		}
		m.label, m.tooltip = continueLabel, progressText(committing, "Continue "+kind, "Continuing "+kind+"...")
	case st.Detached || st.Branch == "":
	default:
		m.kind, m.post = commitSplit, g.primaryPost()
		m.label, m.icon, m.tooltip = g.postCommitButton(m.post, st.Branch, committing)
	}
	return m
}

func (g *Git) publishModel(st *git.Status) commitModel {
	tooltip := fmt.Sprintf("Publish Branch \"%s\"", st.Branch)
	if g.syncRunning() {
		tooltip = fmt.Sprintf("Publishing Branch \"%s\"...", st.Branch)
	}
	return commitModel{kind: commitPublish, label: publishLabel, icon: icons.CloudUpload, tooltip: tooltip}
}

func (g *Git) syncModel(st *git.Status) commitModel {
	tooltip := g.syncTooltip()
	if g.syncRunning() {
		tooltip = syncingHint
	}
	return commitModel{kind: commitSync, label: syncChangesTitle + " " + syncLabel(st.Ahead, st.Behind), icon: icons.Refresh, tooltip: tooltip}
}

func (g *Git) commitEnabled() bool {
	st := g.status()
	if st == nil || g.busy.Get() != "" {
		return false
	}
	resolved := (g.merging() || g.rebasing()) && st.CountConflicted() == 0
	return g.hasChangesToCommit(st) || resolved
}

func (g *Git) commitDisabled() bool {
	return !g.commitEnabled()
}

func (g *Git) commitControl(m commitModel) {
	fill := style.Width(style.Fill)
	switch m.kind {
	case commitSplit:
		o := action.SplitOptions{Variant: action.Primary, Wide: true, ID: "commit", Icon: m.icon, Tooltip: m.tooltip, Keys: commitKeys(),
			Disabled: g.commitDisabled, MenuLabel: commitActionsLabel, Menu: g.commitButtonMenu}
		action.SplitButton(m.label, o).OnClick(func() { g.startCommit(commitOpts{post: m.post}) })
	case commitPlain:
		o := action.ButtonOptions{Variant: action.Primary, ID: "commit", Icon: m.icon, Tooltip: m.tooltip, Keys: commitKeys(), Disabled: g.commitDisabled}
		action.Button(m.label, o).Style(fill).OnClick(func() { g.startCommit(commitOpts{post: postNone}) })
	case commitPublish:
		o := action.ButtonOptions{Variant: action.Primary, ID: "commit", Icon: m.icon, Disabled: g.isBusy, Tooltip: m.tooltip}
		action.Button(m.label, o).Style(fill).OnClick(g.publish)
	case commitSync:
		o := action.ButtonOptions{Variant: action.Primary, ID: "commit", Icon: m.icon, Disabled: g.isBusy, Tooltip: m.tooltip}
		action.Button(m.label, o).Style(fill).OnClick(g.syncChanges)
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
			m.Item(it.label).OnClick(func() {
				g.startCommit(it.opts)
			})
		}
	}
}

func (g *Git) focusCommit() {
	s := &g.commit
	if s.mounted {
		s.field.Focus()
		return
	}
	s.wantFocus = true
}

func (g *Git) FocusCommitMessage() bool {
	if !g.ready() || g.status() == nil {
		return false
	}
	g.focusCommit()
	return true
}

func (g *Git) conflictCount() int {
	st := g.status()
	if st == nil {
		return 0
	}
	return st.CountConflicted()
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

func (g *Git) operationBanner() {
	ui.DynamicOn(g.opState, func(st git.RepoState) {
		if st.Kind == git.StateNone {
			return
		}
		inset := token.PadView.Px() - token.PadNoticeX.Px()
		ui.Column().Style(style.Width(style.Fill), style.NoShrink(true), style.Padding(token.GapStack.Px(), inset, token.Space0.Px(), inset)).Children(func() {
			g.operationCard(st)
		})
	})
}

type operationStep int

const (
	stepNone operationStep = iota
	stepResolve
	stepContinue
)

func (g *Git) operationStep(st git.RepoState) func() operationStep {
	return func() operationStep {
		switch {
		case g.conflictCount() > 0:
			return stepResolve
		case st.Kind != git.StateBisecting:
			return stepContinue
		}
		return stepNone
	}
}

func (g *Git) operationCard(st git.RepoState) {
	p := token.Of()
	title := opTitle(st)
	ui.Column().Style(style.Width(style.Fill), style.Padding(token.PadNoticeY.Px(), token.PadNoticeX.Px()), style.Gap(token.GapStack.Px()), style.Radius(token.RadiusCard.Px()), style.Background(p.Severity.WarningBackground), style.BorderWidth(token.BorderWidth.Px()), style.BorderColor(p.Severity.WarningBorder)).
		Role(ui.RoleStatus).Label(title).Children(func() {
		ui.Row().Style(style.Width(style.Fill), style.Gap(token.GapInline.Px()), style.Align(style.Center)).Children(func() {
			ui.Icon(icons.Warning).Style(style.Width(token.IconSize.Px()), style.Height(token.IconSize.Px()), style.TextColor(p.Severity.Warning), style.NoShrink(true)).AccessHidden(true)
			action.Tooltip(token.TextStrong.Apply(ui.Text(title)).Style(style.TextColor(p.Text.Primary), style.SingleLine(true), style.Grow(1), style.Shrink(1), style.MinWidth(0)).AccessHidden(true), title)
			action.MenuIconButton(icons.More, "Operation Actions", action.IconOptions{}, func(m *ui.Menu) {
				conflicts, busy := g.conflictCount(), g.isBusy()
				if st.Kind != git.StateBisecting {
					m.Item("Continue").Disabled(conflicts > 0 || busy).OnClick(g.continueOp)
				}
				if st.Kind != git.StateMerging && st.Kind != git.StateBisecting {
					m.Item("Skip").Disabled(busy).OnClick(g.skipOp)
				}
				m.Item("Abort").Danger().Disabled(busy).OnClick(g.abortOp)
			})
		})
		ui.Show(func() bool { return g.conflictCount() > 0 }, func() {
			ui.Row().Style(style.Width(style.Fill), style.Height(token.IconSize.Px()), style.Align(style.Center)).Children(func() {
				secondary(func() string { return plural.Count(g.conflictCount(), "conflicted file", "conflicted files") })
			})
		})
		ui.DynamicOn(g.operationStep(st), func(step operationStep) {
			switch step {
			case stepResolve:
				ghshared.SmallButton("Resolve Conflicts", nil).OnClick(g.openConflicts)
			case stepContinue:
				ghshared.SmallButton("Continue", g.isBusy).OnClick(g.continueOp)
			}
		})
	})
}
