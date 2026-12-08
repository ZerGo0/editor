package gitui

import (
	"time"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/settings"
)

type PullMode int

const (
	PullMerge PullMode = iota
	PullRebase
	PullFFOnly
)

const (
	defaultLogPageSize = 300
	defaultBranchName  = "main"
)

type PostCommit int

const (
	PostCommitNone PostCommit = iota
	PostCommitPush
	PostCommitSync
)

type SaveBeforeCommit int

const (
	SaveBeforeCommitAlways SaveBeforeCommit = iota
	SaveBeforeCommitStaged
	SaveBeforeCommitNever
)

type Settings struct {
	AutoFetch   time.Duration
	PullMode    PullMode
	LogPageSize int
	Unified     bool

	ConfirmSync             bool
	RebaseWhenSync          bool
	EnableStatusBarSync     bool
	FollowTagsWhenSync      bool
	ReplaceTagsWhenPull     bool
	IgnoreRebaseWarning     bool
	FetchOnPull             bool
	PruneOnFetch            bool
	PullTags                bool
	AutoStash               bool
	AllowForcePush          bool
	UseForcePushWithLease   bool
	UseForcePushIfIncludes  bool
	ConfirmForcePush        bool
	PushSuccessMessage      bool
	DiscardUntrackedToTrash bool
	OpenDiffOnClick         bool
	ShowInlineOpenFile      bool

	SmartCommit         bool
	SuggestSmartCommit  bool
	SmartCommitTracked  bool
	PostCommit          PostCommit
	RememberPostCommit  bool
	SaveBeforeCommit    SaveBeforeCommit
	EditorCommitInput   bool
	AllowNoVerifyCommit bool
	ConfirmNoVerify     bool
	AlwaysSignOff       bool
	CommitSigning       bool
	ConfirmEmptyCommits bool
	SaveBeforeStash     SaveBeforeCommit
	DefaultBranchName   string

	BlameStatusBar          bool
	BlameStatusTemplate     string
	BlameDecoration         bool
	BlameDecorationTemplate string
	ShortHashLength         int
}

func DefaultSettings() Settings {
	return Settings{PullMode: PullMerge, LogPageSize: defaultLogPageSize, SuggestSmartCommit: true, EditorCommitInput: true,
		ConfirmNoVerify: true, ConfirmEmptyCommits: true, ConfirmSync: true, EnableStatusBarSync: true, PullTags: true,
		UseForcePushWithLease: true, UseForcePushIfIncludes: true, ConfirmForcePush: true,
		BlameStatusBar: true, BlameStatusTemplate: settings.DefaultBlameStatusBarTemplate, BlameDecorationTemplate: settings.DefaultBlameDecorationTemplate,
		ShortHashLength: defaultShortHashLength, DiscardUntrackedToTrash: true, OpenDiffOnClick: true, ShowInlineOpenFile: true, DefaultBranchName: defaultBranchName}
}

func (g *Git) SetSettings(s Settings) {
	if s.LogPageSize <= 0 {
		s.LogPageSize = defaultLogPageSize
	}
	changed := g.settings.Peek().AutoFetch != s.AutoFetch
	g.settings.Set(s)
	if !s.RememberPostCommit {
		g.commit.post.Set(postDefault)
	}
	if !g.diffOpts.layoutSet {
		g.diffOpts.layout = layoutSideBySide
		if s.Unified {
			g.diffOpts.layout = layoutUnified
		}
	}
	if changed {
		g.scheduleAutoFetch()
	}
}

func (g *Git) logPageSize() int {
	if g == nil {
		return defaultLogPageSize
	}
	if size := g.settings.Peek().LogPageSize; size > 0 {
		return size
	}
	return defaultLogPageSize
}

func (g *Git) pullOptions(rebase bool) git.PullOptions {
	s := g.settings.Peek()
	return git.PullOptions{
		Rebase:    rebase || s.PullMode == PullRebase,
		FFOnly:    !rebase && s.PullMode == PullFFOnly,
		Tags:      s.PullTags,
		AutoStash: s.AutoStash,
	}
}

func (g *Git) scheduleAutoFetch() {
	if g.autoFetch != nil {
		g.autoFetch.Stop()
		g.autoFetch = nil
	}
	interval := g.settings.Peek().AutoFetch
	if g.closed || !g.ready() || interval <= 0 {
		return
	}
	g.autoFetch = time.AfterFunc(interval, func() { g.post(g.fetchQuietly) })
}

func (g *Git) fetchQuietly() {
	if !g.ready() {
		return
	}
	if g.busy.Peek() != "" || g.remoteTask() != nil {
		g.scheduleAutoFetch()
		return
	}
	r, prune := g.repo, g.settings.Peek().PruneOnFetch
	applog.Go(func() {
		err := r.Fetch(g.ctx, "", prune, nil)
		g.post(func() {
			if err == nil {
				g.refreshNow()
			}
			g.scheduleAutoFetch()
		})
	})
}
