package workspace

import (
	"errors"
	"strings"
	"time"

	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/gitui"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/plural"
	"github.com/ZerGo0/editor/internal/settings"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	SourceControlView = "scm"
	GitPanel          = "git"
	annotateLabel     = "Annotate with Git Blame"
	fileScheme        = "file"
)

var errNoFolderPicker = errors.New("no folder picker in this window")

var pullModes = map[string]gitui.PullMode{
	settings.PullMerge:  gitui.PullMerge,
	settings.PullRebase: gitui.PullRebase,
	settings.PullFFOnly: gitui.PullFFOnly,
}

var postCommitCommands = map[string]gitui.PostCommit{
	settings.PostCommitNone: gitui.PostCommitNone,
	settings.PostCommitPush: gitui.PostCommitPush,
	settings.PostCommitSync: gitui.PostCommitSync,
}

var saveBeforeCommit = map[string]gitui.SaveBeforeCommit{
	settings.SaveBeforeCommitAlways: gitui.SaveBeforeCommitAlways,
	settings.SaveBeforeCommitStaged: gitui.SaveBeforeCommitStaged,
	settings.SaveBeforeCommitNever:  gitui.SaveBeforeCommitNever,
}

func (w *Workspace) initGit() {
	w.addSideView(toolView{id: SourceControlView, title: "Source Control", command: "workbench.view.scm", icon: icons.GitBranch, view: w.gitSideView, badge: w.gitChangeCount, badgeTip: pendingChangesTip, actions: w.gitTitleActions, focus: w.focusCommitMessage})
	w.addPanel(toolView{id: GitPanel, title: "Git", command: "git.showLog", icon: icons.Commit, view: w.gitLogPanel})
	w.statusLeft = append(w.statusLeft, w.gitStatusItems)
}

func (w *Workspace) attachGit() {
	w.git = gitui.New(w)
	w.applyGitSettings()
	w.git.OnHeadChange(w.headChanged)
	w.git.OnStatus(w.tree.SetGit)
	w.git.OnToggleWrap(w.ToggleWordWrap)
}

func (w *Workspace) applyGitSettings() {
	if w.git == nil {
		return
	}
	s := w.settings
	w.git.SetSettings(gitui.Settings{
		AutoFetch:   time.Duration(s.Int(settings.GitAutoFetch)) * time.Minute,
		PullMode:    pullModes[s.String(settings.GitPullMode)],
		LogPageSize: s.Int(settings.GitLogPageSize),
		Unified:     !s.Bool(settings.DiffSideBySide),

		ConfirmSync:             s.Bool(settings.GitConfirmSync),
		RebaseWhenSync:          s.Bool(settings.GitRebaseWhenSync),
		EnableStatusBarSync:     s.Bool(settings.GitEnableStatusBarSync),
		FollowTagsWhenSync:      s.Bool(settings.GitFollowTagsWhenSync),
		ReplaceTagsWhenPull:     s.Bool(settings.GitReplaceTagsWhenPull),
		IgnoreRebaseWarning:     s.Bool(settings.GitIgnoreRebaseWarning),
		FetchOnPull:             s.Bool(settings.GitFetchOnPull),
		PruneOnFetch:            s.Bool(settings.GitPruneOnFetch),
		PullTags:                s.Bool(settings.GitPullTags),
		AutoStash:               s.Bool(settings.GitAutoStash),
		AllowForcePush:          s.Bool(settings.GitAllowForcePush),
		UseForcePushWithLease:   s.Bool(settings.GitUseForcePushWithLease),
		UseForcePushIfIncludes:  s.Bool(settings.GitUseForcePushIfIncludes),
		ConfirmForcePush:        s.Bool(settings.GitConfirmForcePush),
		PushSuccessMessage:      s.Bool(settings.GitShowPushSuccessNotification),
		DiscardUntrackedToTrash: s.Bool(settings.GitDiscardUntrackedToTrash),
		OpenDiffOnClick:         s.Bool(settings.GitOpenDiffOnClick),
		ShowInlineOpenFile:      s.Bool(settings.GitShowInlineOpenFileAction),

		SmartCommit:         s.Bool(settings.GitEnableSmartCommit),
		SuggestSmartCommit:  s.Bool(settings.GitSuggestSmartCommit),
		SmartCommitTracked:  s.String(settings.GitSmartCommitChanges) == settings.SmartCommitTracked,
		PostCommit:          postCommitCommands[s.String(settings.GitPostCommitCommand)],
		RememberPostCommit:  s.Bool(settings.GitRememberPostCommitCommand),
		SaveBeforeCommit:    saveBeforeCommit[s.String(settings.GitPromptToSaveFilesBeforeCommit)],
		EditorCommitInput:   s.Bool(settings.GitUseEditorAsCommitInput),
		AllowNoVerifyCommit: s.Bool(settings.GitAllowNoVerifyCommit),
		ConfirmNoVerify:     s.Bool(settings.GitConfirmNoVerifyCommit),
		AlwaysSignOff:       s.Bool(settings.GitAlwaysSignOff),
		CommitSigning:       s.Bool(settings.GitEnableCommitSigning),
		ConfirmEmptyCommits: s.Bool(settings.GitConfirmEmptyCommits),
		SaveBeforeStash:     saveBeforeCommit[s.String(settings.GitPromptToSaveFilesBeforeStash)],
		DefaultBranchName:   s.String(settings.GitDefaultBranchName),

		BlameStatusBar:          s.Bool(settings.GitBlameStatusBarItem),
		BlameStatusTemplate:     s.String(settings.GitBlameStatusBarTemplate),
		BlameDecoration:         s.Bool(settings.GitBlameEditorDecoration),
		BlameDecorationTemplate: s.String(settings.GitBlameDecorationTemplate),
		ShortHashLength:         s.Int(settings.GitCommitShortHashLength),
	})
}

func (w *Workspace) PickFolder(title string) (string, error) {
	if w.env.PickFolder == nil {
		return "", errNoFolderPicker
	}
	paths, err := w.env.PickFolder(w.win, title)
	if err != nil || len(paths) == 0 {
		return "", err
	}
	return paths[0], nil
}

func (w *Workspace) OpenFolder(root string, newWindow bool) {
	if w.env.OpenFolder != nil {
		w.env.OpenFolder(w.win, root, !newWindow)
	}
}

func (w *Workspace) ShowSourceControl() { w.ShowSideView(SourceControlView) }

func (w *Workspace) focusCommitMessage() bool {
	return w.git != nil && w.git.FocusCommitMessage()
}

func pendingChangesTip(n int) string {
	return plural.Count(n, "pending change", "pending changes")
}

func (w *Workspace) gitSideView(c *ui.Context) {
	if w.git == nil {
		detail.Loading(c, loadingLabel)
		return
	}
	w.git.SideView(c)
}

func (w *Workspace) gitTitleActions(c *ui.Context) {
	if w.git != nil {
		w.git.TitleActions(c)
	}
}

func (w *Workspace) ActiveViewID() string {
	if t := w.active.ActiveTab(); t != nil && isVirtual(t.Path) {
		return strings.TrimPrefix(t.Path, virtualPrefix)
	}
	return ""
}

func (w *Workspace) diffContext() (active, focused bool) {
	if w.git == nil {
		return false, false
	}
	return w.git.DiffContext()
}

func (w *Workspace) resourceScheme(t *layout.Tab) (string, bool) {
	if w.git != nil {
		if scheme, right := w.git.DiffResource(); scheme != "" {
			return scheme, right
		}
	}
	if t != nil && onDisk(t.Path) {
		return fileScheme, false
	}
	return "", false
}

func (w *Workspace) SourceControlFocused() bool {
	return !w.sidebarHidden && w.focus.side && w.tools.side == SourceControlView
}

func (w *Workspace) OpenViewWith(id, title string, view func(c *ui.Context), preview, focus bool) {
	p := virtualPrefix + id
	w.virtual[p] = &virtualTab{title: title, view: view}
	w.OpenFile(p, preview, focus)
}

func (w *Workspace) gitLogPanel(c *ui.Context) {
	if w.git == nil {
		detail.Loading(c, loadingLabel)
		return
	}
	w.git.LogPanel(c)
}

func (w *Workspace) gitChangeCount() int {
	if w.git == nil {
		return 0
	}
	return w.git.ChangeCount()
}

func (w *Workspace) gitStatusItems(c *ui.Context) {
	if w.git != nil {
		w.git.StatusItems(c)
	}
}

func (w *Workspace) gitBlameStatus(c *ui.Context) {
	if w.git != nil {
		w.git.BlameStatusItem(c)
	}
}

func (w *Workspace) RunGit(id string) {
	if w.git == nil {
		return
	}
	w.git.Run(id)
	if id == "git.commit" {
		w.ShowSideView(SourceControlView)
	}
}

func (w *Workspace) gitFrame() {
	if w.git != nil && w.git.WantsPanel() {
		w.ShowPanel(GitPanel)
	}
}

func (w *Workspace) applyDiffBase(tab *layout.Tab) {
	if w.git == nil {
		return
	}
	base := w.git.Base(tab.Path)
	if tab.Editor == nil {
		return
	}
	if base == nil {
		base = tab.Editor.Buffer
	}
	if tab.Editor.DiffBase != base {
		tab.Editor.DiffBase = base
	}
}

func (w *Workspace) gutterClick(tab *layout.Tab, line int) {
	st := tab.Editor
	if st == nil {
		return
	}
	if g := w.groupOf(tab); g != nil {
		w.activate(g, tab)
	}
	if w.git != nil && w.git.HasChangeAt(tab.Path, st.Buffer, line) {
		st.GoTo(editor.Pos{Line: line})
		w.git.Run("git.showChange")
		return
	}
	selectLine(st, line)
	w.gutter = &gutterDrag{st: st, line: line}
}

func selectLine(st *editor.State, line int) {
	st.Select(lineOffset(st.Buffer, line), lineOffset(st.Buffer, line+1))
}

func (w *Workspace) groupOf(tab *layout.Tab) *layout.Group {
	for _, g := range w.layout.Groups() {
		if g.Index(tab) >= 0 {
			return g
		}
	}
	return nil
}

func (w *Workspace) gitEditorItems(m *ui.Menu) {
	path := w.ActivePath()
	if w.git == nil || path == "" {
		return
	}
	m.Separator()
	if m.Item(annotateLabel).Checked(w.git.Annotated(path)).Chosen() {
		w.RunGit("git.annotate")
	}
	w.commandItem(m, "Show History for Current File", "git.fileHistory")
	w.commandItem(m, "Show Diff with HEAD", "git.showDiff")
	w.commandItem(m, "Revert Selected Ranges", "git.revertSelectedRanges")
}

func (w *Workspace) headChanged() {
	w.scheduleIgnored()
	if w.prs != nil {
		w.prs.BranchChanged()
	}
	if w.issues != nil {
		w.issues.BranchChanged()
	}
}
