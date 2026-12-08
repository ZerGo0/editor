package gitui

import (
	"context"
	"errors"
	"fmt"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	pushPreviewLimit = 100
	forcePushNote    = "Force push replaces the remote history."
)

type pushFiles struct {
	files  []git.ChangedFile
	err    error
	loaded bool
}

type previewKind int

const (
	previewFailed previewKind = iota
	previewLoading
	previewEmpty
	previewShown
)

type pushState struct {
	open       *ui.Signal[bool]
	loading    *ui.Signal[bool]
	err        *ui.Signal[error]
	gen        int
	commits    *ui.Signal[[]git.Commit]
	newBranch  *ui.Signal[bool]
	selected   *ui.Signal[string]
	files      *ui.Signal[pushFiles]
	filesFor   string
	remote     *ui.Signal[string]
	target     *ui.Signal[string]
	force      *ui.Signal[bool]
	tags       *ui.Signal[bool]
	remoteName *ui.Signal[string]
	remoteURL  *ui.Signal[string]
}

func newPushState() pushState {
	return pushState{
		open:       ui.NewSignal(false),
		loading:    ui.NewSignal(false),
		err:        ui.NewSignalFunc[error](nil, nil),
		commits:    ui.NewSignalFunc[[]git.Commit](nil, nil),
		newBranch:  ui.NewSignal(false),
		selected:   ui.NewSignal(""),
		files:      ui.NewSignalFunc(pushFiles{}, nil),
		remote:     ui.NewSignal(""),
		target:     ui.NewSignal(""),
		force:      ui.NewSignal(false),
		tags:       ui.NewSignal(false),
		remoteName: ui.NewSignal(defaultRemoteName),
		remoteURL:  ui.NewSignal(""),
	}
}

func (s *pushState) kind() previewKind {
	switch {
	case s.err.Get() != nil:
		return previewFailed
	case s.loading.Get():
		return previewLoading
	case len(s.commits.Get()) == 0:
		return previewEmpty
	}
	return previewShown
}

func (s *pushState) selectedCommit() (git.Commit, bool) {
	oid := s.selected.Peek()
	for _, cm := range s.commits.Peek() {
		if cm.OID == oid {
			return cm, true
		}
	}
	return git.Commit{}, false
}

func (g *Git) openPush() {
	if !g.ready() {
		return
	}
	s := &g.push
	s.gen++
	s.loading.Set(false)
	s.err.Set(nil)
	s.commits.Set(nil)
	s.newBranch.Set(false)
	s.selected.Set("")
	s.files.Set(pushFiles{})
	s.filesFor = ""
	s.remote.Set(g.defaultRemote())
	s.force.Set(false)
	s.tags.Set(false)
	s.remoteName.Set(defaultRemoteName)
	s.remoteURL.Set("")
	target := g.currentBranch()
	if st := g.status(); st != nil && st.Upstream != "" {
		if _, branch, ok := strings.Cut(st.Upstream, "/"); ok {
			target = branch
		}
	}
	s.target.Set(target)
	s.open.Set(true)
	g.loadOutgoing()
}

func (g *Git) loadOutgoing() {
	s := &g.push
	s.gen++
	gen, r := s.gen, g.repo
	s.loading.Set(true)
	s.err.Set(nil)
	applog.Go(func() {
		commits, err := r.OutgoingCommits(g.ctx)
		newBranch := errors.Is(err, git.ErrNoUpstream)
		if newBranch {
			commits, err = r.Log(g.ctx, git.LogOptions{Revs: []string{headRev}, Max: pushPreviewLimit})
		}
		g.post(func() {
			if gen != s.gen {
				return
			}
			s.loading.Set(false)
			s.err.Set(err)
			s.newBranch.Set(newBranch)
			s.commits.Set(commits)
			selected := ""
			if len(commits) > 0 {
				selected = commits[0].OID
			}
			s.selected.Set(selected)
		})
	})
}

func (g *Git) loadPushFiles(oid string) {
	s := &g.push
	s.filesFor = oid
	s.files.Set(pushFiles{})
	r := g.repo
	applog.Go(func() {
		files, err := r.CommitFiles(g.ctx, oid)
		g.post(func() {
			if s.filesFor == oid {
				s.files.Set(pushFiles{files: files, err: err, loaded: true})
			}
		})
	})
}

func (g *Git) pushDialog() {
	s := &g.push
	g.closeWhenUnavailable(s.open)
	modal(s.open, "Push Commits", token.DialogWidthWide, func() {
		ui.DynamicOn(func() bool { return len(g.remoteList()) == 0 }, func(none bool) {
			if none {
				g.defineRemote()
				return
			}
			g.pushForm()
		})
	})
}

func (g *Git) pushForm() {
	s := &g.push
	forced := func() bool { return s.force.Get() && g.settings.Get().AllowForcePush }
	g.pushTarget()
	g.pushPreview()
	ui.Row().Style(style.Gap(token.GapGroup.Px()), style.Wrap(true)).Children(func() {
		ui.Show(func() bool { return g.settings.Get().AllowForcePush }, func() {
			action.Checkbox("Force push", s.force, action.ChoiceOptions{})
		})
		action.Checkbox("Push tags", s.tags, action.ChoiceOptions{})
	})
	ui.Show(forced, func() { feedback.Notice(feedback.NoticeOptions{Tone: token.ToneWarning, Text: forcePushNote}) })
	target := func() string { return strings.TrimSpace(s.target.Get()) }
	disabled := func() bool {
		t := target()
		return g.isBusy() || t == "" || s.remote.Get() == "" || checkName(t) != nil
	}
	ui.DynamicOn(forced, func(force bool) {
		label := "Push"
		if force {
			label = "Force Push"
		}
		dialogButtons(func() { s.open.Set(false) }, label, disabled, func() { g.runPush(strings.TrimSpace(s.target.Peek())) })
	})
}

func (g *Git) pushTarget() {
	s := &g.push
	remotes := func() []action.Option[string] {
		list := g.remoteList()
		opts := make([]action.Option[string], len(list))
		for i, r := range list {
			opts[i] = action.Option[string]{Value: r.Name, Label: r.Name}
		}
		return opts
	}
	ui.Row().Style(style.Width(style.Fill), style.Gap(token.GapControl.Px()), style.Align(style.Center)).Children(func() {
		token.TextStrong.Apply(ui.Text(g.headLabel)).Style(style.SingleLine(true), style.Shrink(0))
		secondary("\u2192").Style(style.NoShrink(true))
		action.Select("Push Remote", s.remote, remotes, action.SelectOptions{Width: token.FieldWidthSmall})
		secondary(":").Style(style.NoShrink(true))
		ui.Row().Style(style.Grow(1), style.MinWidth(0)).Children(func() {
			field.TextInput("Target Branch", s.target, field.InputOptions{Placeholder: "Target branch", ID: "push-target"})
		})
	})
	ui.Show(s.newBranch, func() { secondary("New branch: the branch has no upstream yet, so it is set on push.") })
}

func (g *Git) pushPreview() {
	s := &g.push
	ui.DynamicOn(s.kind, func(k previewKind) {
		switch k {
		case previewFailed:
			errorState("Cannot load the outgoing commits", s.err.Peek(), g.loadOutgoing)
		case previewLoading:
			pushSkeleton("Loading outgoing commits")
		case previewEmpty:
			emptyState("No commits to push", "You can still push tags or create the branch on the remote.")
		default:
			g.pushColumnsView()
		}
	})
}

func (g *Git) pushColumnsView() {
	s := &g.push
	ui.Watch(s.selected.Get, func(oid, _ string) {
		if oid != "" && s.filesFor != oid {
			g.loadPushFiles(oid)
		}
	})
	pushColumns(func() {
		pushColumn(func() {
			list.View(s.commits, func(cm git.Commit) string { return cm.OID },
				list.ViewOptions[git.Commit, string]{Label: "Outgoing Commits", Select: s.selected, RowLabel: func(cm git.Commit) string { return cm.Subject }},
				pushCommitItem)
		})
		pushColumn(func() {
			ui.DynamicOn(func() pushFilesKind { return s.filesKind() }, func(k pushFilesKind) {
				switch k {
				case pushFilesFailed:
					errorState("Cannot load the files", s.files.Peek().err, func() { g.loadPushFiles(s.filesFor) })
				case pushFilesLoading:
					filesSkeleton("Loading files")
				default:
					list.View(func() []git.ChangedFile { return s.files.Get().files }, func(f git.ChangedFile) string { return f.Path },
						list.ViewOptions[git.ChangedFile, string]{Label: "Commit Files", RowLabel: func(f git.ChangedFile) string { return f.Path }},
						func(f git.ChangedFile) list.Item {
							return changedFileItem(f.Path, f.Status, func(preview, focus bool) {
								if cm, ok := s.selectedCommit(); ok {
									g.openDiffWith(commitSource(cm, f), preview, focus)
								}
							})
						})
				}
			})
		})
	})
}

type pushFilesKind int

const (
	pushFilesFailed pushFilesKind = iota
	pushFilesLoading
	pushFilesShown
)

func (s *pushState) filesKind() pushFilesKind {
	f := s.files.Get()
	switch {
	case f.err != nil:
		return pushFilesFailed
	case !f.loaded:
		return pushFilesLoading
	}
	return pushFilesShown
}

func pushCommitItem(cm git.Commit) list.Item {
	c := ui.Current()
	return list.Item{Label: cm.Subject, Icon: icons.Commit, Description: shortHash(cm.OID),
		Tooltip: fmt.Sprintf("%s, %s", cm.Author, formatTime(cm.AuthorTime, c.Now()))}
}

func pushColumns(body func()) {
	ui.Row().Style(style.Width(style.Fill), style.Height(token.ListHeightMax.Px()), style.Gap(token.GapControl.Px())).Children(body)
}

func pushColumn(body func()) {
	bordered(ui.Column().Style(style.Grow(1), style.Basis(0), style.Height(style.Fill), style.MinWidth(0))).Children(body)
}

func (g *Git) runPush(target string) {
	s := &g.push
	branch := g.currentBranch()
	refspec := target
	if branch == "" || branch != target {
		refspec = headRev + ":" + headsPrefix + target
	}
	opts := git.PushOptions{Remote: s.remote.Peek(), Branch: refspec, Tags: s.tags.Peek(), SetUpstream: s.newBranch.Peek() && branch != ""}
	g.withForceMode(s.force.Peek() && g.settings.Peek().AllowForcePush, func(mode git.ForceMode) {
		s.open.Set(false)
		opts.Force = mode
		g.startPush(opts, false)
	})
}

func (g *Git) defineRemote() {
	s := &g.push
	paragraph("This repository has no remote. Define one to push.")
	field.TextInput("Remote Name", s.remoteName, field.InputOptions{Placeholder: "Name", ID: "remote-name"})
	field.TextInput("Remote URL", s.remoteURL, field.InputOptions{Placeholder: "URL", AutoFocus: true, ID: "remote-url"})
	name := func() string { return strings.TrimSpace(s.remoteName.Get()) }
	url := func() string { return strings.TrimSpace(s.remoteURL.Get()) }
	disabled := func() bool { return checkName(name()) != nil || checkURL(url()) != nil }
	dialogButtons(func() { s.open.Set(false) }, "Define Remote", disabled, func() {
		name, url := name(), url()
		g.doSimple("Define Remote", func(ctx context.Context, r repo) error { return r.AddRemote(ctx, name, url) }, func() {
			s.remote.Set(name)
			g.loadOutgoing()
		})
	})
}
