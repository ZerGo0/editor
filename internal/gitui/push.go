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

// TODO(mygo 1.0): ui.ListState is gone: List takes items, a key and a row function; selection is a *ui.Signal[K] or a *ui.Set[K]
type pushState struct {
	open       bool
	loading    bool
	err        error
	gen        int
	commits    []git.Commit
	newBranch  bool
	list       ui.ListState
	selected   int
	files      []git.ChangedFile
	filesFor   string
	filesErr   error
	fileList   ui.ListState
	remote     string
	target     string
	force      bool
	tags       bool
	remoteName string
	remoteURL  string
}

func (g *Git) openPush() {
	if !g.ready() {
		return
	}
	s := &g.push
	*s = pushState{open: true, selected: -1, remote: g.defaultRemote(), remoteName: defaultRemoteName}
	s.target = g.currentBranch()
	if st := g.status(); st != nil && st.Upstream != "" {
		if _, branch, ok := strings.Cut(st.Upstream, "/"); ok {
			s.target = branch
		}
	}
	g.loadOutgoing()
}

func (g *Git) loadOutgoing() {
	s := &g.push
	s.gen++
	gen, r := s.gen, g.repo
	s.loading, s.err = true, nil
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
			s.loading, s.err, s.commits, s.newBranch = false, err, commits, newBranch
			s.selected = -1
			if len(commits) > 0 {
				s.selected = 0
			}
		})
	})
}

func (g *Git) loadPushFiles(oid string) {
	s := &g.push
	s.filesFor, s.files, s.filesErr = oid, nil, nil
	r := g.repo
	applog.Go(func() {
		files, err := r.CommitFiles(g.ctx, oid)
		g.post(func() {
			if s.filesFor == oid {
				s.files, s.filesErr = files, err
			}
		})
	})
}

func (g *Git) pushDialog() {
	s := &g.push
	if s.open && !g.ready() {
		s.open = false
	}
	modal(&s.open, "Push Commits", token.DialogWidthWide, func() {
		if len(g.remoteList()) == 0 {
			g.defineRemote()
			return
		}
		g.pushTarget()
		g.pushPreview()
		// TODO(mygo 1.0): .Gap(token.GapGroup.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		ui.Row().Style(style.Gap(token.GapGroup.Px()), style.Wrap(true)).Children(func() {
			if g.settings.Get().AllowForcePush {
				action.Checkbox("Force push", &s.force, action.ChoiceOptions{})
			}
			action.Checkbox("Push tags", &s.tags, action.ChoiceOptions{})
		})
		if s.force && g.settings.Get().AllowForcePush {
			feedback.Notice(feedback.NoticeOptions{Tone: token.ToneWarning, Text: forcePushNote})
		}
		target := strings.TrimSpace(s.target)
		action := "Push"
		if s.force && g.settings.Get().AllowForcePush {
			action = "Force Push"
		}
		disabled := g.busy.Get() != "" || target == "" || s.remote == "" || checkName(target) != nil
		dialogButtons(func() { s.open = false }, action, disabled, func() { g.runPush(target) })
	})
}

func (g *Git) pushTarget() {
	s := &g.push
	remotes := make([]action.Option[string], len(g.remoteList()))
	for i, r := range g.remoteList() {
		remotes[i] = action.Option[string]{Value: r.Name, Label: r.Name}
	}
	// TODO(mygo 1.0): .Gap(token.GapControl.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	ui.Row().Style(style.Width(style.Fill), style.Gap(token.GapControl.Px()), style.Align(style.Center)).Children(func() {
		token.TextStrong.Apply(ui.Text(g.headLabel())).SingleLine().Shrink(0)
		secondary("\u2192").Style(style.NoShrink(true))
		action.Select("Push Remote", &s.remote, remotes, action.SelectOptions{Width: token.FieldWidthSmall})
		secondary(":").Style(style.NoShrink(true))
		ui.Row().Style(style.Grow(1), style.MinWidth(0)).Children(func() {
			field.TextInput("Target Branch", &s.target, field.InputOptions{Placeholder: "Target branch", ID: "push-target"})
		})
	})
	if s.newBranch {
		secondary("New branch: the branch has no upstream yet, so it is set on push.")
	}
}

func (g *Git) pushPreview() {
	c := ui.Current()
	s := &g.push
	switch {
	case s.err != nil:
		errorState("Cannot load the outgoing commits", s.err, g.loadOutgoing)
		return
	case s.loading:
		pushSkeleton("Loading outgoing commits")
		return
	case len(s.commits) == 0:
		emptyState("No commits to push", "You can still push tags or create the branch on the remote.")
		return
	}
	commits := s.commits
	if s.selected >= 0 && s.selected < len(commits) && s.filesFor != commits[s.selected].OID {
		g.loadPushFiles(commits[s.selected].OID)
	}
	pushColumns(func() {
		s.list.Key = func(i int) any { return commits[i].OID }
		s.list.Selected = &s.selected
		pushColumn(func() {
			// TODO(mygo 1.0): c.Key is gone: give an element its key with .Key(k), and keyed rows with ui.For
			list.View(c.Key("push-commits"), &s.list, len(commits), list.ViewOptions{Label: "Outgoing Commits", RowLabel: func(i int) string { return commits[i].Subject }}, func(i int) list.Item {
				return pushCommitItem(commits[i])
			})
		})
		pushColumn(func() {
			switch {
			case s.filesErr != nil:
				errorState("Cannot load the files", s.filesErr, func() { g.loadPushFiles(s.filesFor) })
			case s.files == nil:
				filesSkeleton("Loading files")
			default:
				files := s.files
				list.View(c.Key("push-files"), &s.fileList, len(files), list.ViewOptions{Label: "Commit Files", RowLabel: func(i int) string { return files[i].Path }}, func(i int) list.Item {
					f := files[i]
					cm := commits[s.selected]
					return changedFileItem(f.Path, f.Status, func(preview, focus bool) { g.openDiffWith(commitSource(cm, f), preview, focus) })
				})
			}
		})
	})
}

func pushCommitItem(cm git.Commit) list.Item {
	c := ui.Current()
	return list.Item{Label: cm.Subject, Icon: icons.Commit, Description: shortHash(cm.OID),
		Tooltip: fmt.Sprintf("%s, %s", cm.Author, formatTime(cm.AuthorTime, c.Now()))}
}

func pushColumns(body func()) {
	// TODO(mygo 1.0): .Height(token.ListHeightMax.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Height(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	// TODO(mygo 1.0): .Gap(token.GapControl.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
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
	opts := git.PushOptions{Remote: s.remote, Branch: refspec, Tags: s.tags, SetUpstream: s.newBranch && branch != ""}
	g.withForceMode(s.force && g.settings.Get().AllowForcePush, func(mode git.ForceMode) {
		s.open = false
		opts.Force = mode
		g.startPush(opts, false)
	})
}

func (g *Git) defineRemote() {
	s := &g.push
	paragraph("This repository has no remote. Define one to push.")
	field.TextInput("Remote Name", &s.remoteName, field.InputOptions{Placeholder: "Name", ID: "remote-name"})
	field.TextInput("Remote URL", &s.remoteURL, field.InputOptions{Placeholder: "URL", AutoFocus: true, ID: "remote-url"})
	name, url := strings.TrimSpace(s.remoteName), strings.TrimSpace(s.remoteURL)
	disabled := checkName(name) != nil || checkURL(url) != nil
	dialogButtons(func() { s.open = false }, "Define Remote", disabled, func() {
		g.doSimple("Define Remote", func(ctx context.Context, r repo) error { return r.AddRemote(ctx, name, url) }, func() {
			s.remote = name
			g.loadOutgoing()
		})
	})
}
