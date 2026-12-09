package prui

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/fsutil"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/ZerGo0/editor/internal/plural"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	modePR        = "pr"
	modeSince     = "since"
	modeLocal     = "local"
	noPRInTabHint = "This pull request is not open, so comments cannot be added."
)

type diffSpec struct {
	mode   string
	oldRef string
}

func (t *diffTab) selectedCode(r editor.DiffLineRange) string {
	if r.Side != editor.DiffNew || t.state == nil {
		return ""
	}
	lines := make([]string, 0, r.End-r.Start+1)
	for i := r.Start; i <= r.End && i < t.state.New.LineCount(); i++ {
		lines = append(lines, t.state.New.Line(i))
	}
	return strings.Join(lines, "\n")
}

func (p *PRs) ensureReview(ctx context.Context, d *prData, pending string) (string, error) {
	if pending != "" {
		return pending, nil
	}
	return p.be.StartReview(ctx, p.repo, d.number)
}

func (p *PRs) commentAt(t *diffTab, r editor.DiffLineRange) {
	d := t.data
	if !d.isOpen() {
		p.Host.Notify(noPRInTabHint)
		return
	}
	if t.spec.mode != modePR {
		p.Host.Notify("Open the file from the changed files of the pull request to comment on it.")
		return
	}
	pending := d.pendingReview
	opts := lineComment(r, t.file.Path, "")
	where := fmt.Sprintf("%s:%d", t.file.Path, opts.Line)
	p.openDialog(dialog{
		title:       "Comment on " + where,
		hint:        "The comment is added to your pending review. Submit the review from the pull request tab.",
		placeholder: "Leave a comment",
		action:      "Add Review Comment",
		suggest:     t.selectedCode(r),
		validate:    requireBody("Write a comment first."),
		submit: func(ctx context.Context, in dialogInput) (func(), error) {
			id, err := p.ensureReview(ctx, d, pending)
			if err != nil {
				return nil, err
			}
			o := opts
			o.Body = in.body
			thread, err := p.be.AddReviewComment(ctx, id, o)
			if err != nil {
				return nil, err
			}
			return func() {
				d.pendingReview = id
				d.editThreads(func(threads []github.Thread) []github.Thread { return append(threads, thread) })
			}, nil
		},
	})
}

func (p *PRs) commentOnFile(t *diffTab) {
	d := t.data
	if !d.isOpen() {
		p.Host.Notify(noPRInTabHint)
		return
	}
	pending, filePath := d.pendingReview, t.file.Path
	p.openDialog(dialog{
		title:       "Comment on " + filePath,
		hint:        "The comment is added to your pending review and applies to the whole file.",
		placeholder: "Leave a comment",
		action:      "Add File Comment",
		validate:    requireBody("Write a comment first."),
		submit: func(ctx context.Context, in dialogInput) (func(), error) {
			id, err := p.ensureReview(ctx, d, pending)
			if err != nil {
				return nil, err
			}
			if err := p.be.AddFileThread(ctx, id, filePath, in.body); err != nil {
				return nil, err
			}
			return func() {
				d.pendingReview = id
				d.touch()
				p.loadDetail(d)
			}, nil
		},
	})
}

func (p *PRs) replyTo(d *prData, th github.Thread) {
	last := ""
	if n := len(th.Comments); n > 0 {
		last = th.Comments[n-1].Author
	}
	var checks []dialogCheck
	if !th.Resolved {
		checks = []dialogCheck{{label: resolveAfterLabel}}
	}
	p.openDialog(dialog{
		title:       "Reply to " + last,
		placeholder: "Write a reply",
		action:      "Reply",
		checks:      checks,
		validate:    requireBody("Write a reply first."),
		submit: func(ctx context.Context, in dialogInput) (func(), error) {
			comment, err := p.be.Reply(ctx, th.ID, in.body)
			if err != nil {
				return nil, err
			}
			resolve := len(in.checks) > 0 && in.checks[0]
			var resolveErr error
			if resolve {
				resolveErr = p.be.ResolveThread(ctx, th.ID)
			}
			return func() {
				d.editThreads(func(threads []github.Thread) []github.Thread {
					for i := range threads {
						if threads[i].ID == th.ID {
							threads[i].Comments = append(threads[i].Comments, comment)
							threads[i].Resolved = threads[i].Resolved || resolve && resolveErr == nil
						}
					}
					return threads
				})
				if resolveErr != nil {
					p.Host.ShowError("The reply was sent, but the thread was not resolved", resolveErr)
				}
			}, nil
		},
	})
}

func (p *PRs) editThreadComment(d *prData, th github.Thread, cm github.Comment) {
	p.openDialog(dialog{
		title:       "Edit Comment",
		placeholder: "Comment",
		action:      "Save",
		body:        cm.Body,
		validate:    requireBody("The comment cannot be empty."),
		submit: func(ctx context.Context, in dialogInput) (func(), error) {
			if err := p.be.EditComment(ctx, commentReview, cm.ID, in.body); err != nil {
				return nil, err
			}
			return func() {
				d.editThreads(func(threads []github.Thread) []github.Thread {
					for i := range threads {
						for j := range threads[i].Comments {
							if threads[i].Comments[j].ID == cm.ID {
								threads[i].Comments[j].Body = in.body
							}
						}
					}
					return threads
				})
			}, nil
		},
	})
}

func (p *PRs) deleteThreadComment(d *prData, cm github.Comment) {
	p.confirmThen("Delete this comment?", "This cannot be undone.", "Delete", func() {
		be := p.be
		p.Act(d.busy, "Deleting comment", "Cannot delete the comment", func(ctx context.Context) (func(), error) {
			if err := be.DeleteComment(ctx, commentReview, cm.ID); err != nil {
				return nil, err
			}
			return func() {
				d.editThreads(func(threads []github.Thread) []github.Thread {
					for i := range threads {
						threads[i].Comments = slices.DeleteFunc(threads[i].Comments, func(x github.Comment) bool { return x.ID == cm.ID })
					}
					return slices.DeleteFunc(threads, func(t github.Thread) bool { return len(t.Comments) == 0 })
				})
			}, nil
		})
	})
}

func (p *PRs) setResolved(d *prData, th github.Thread, resolved bool) {
	label, failure := "Resolving thread", "Cannot resolve thread"
	if !resolved {
		label, failure = "Reopening thread", "Cannot unresolve thread"
	}
	be := p.be
	p.Act(d.busy, label, failure, func(ctx context.Context) (func(), error) {
		var err error
		if resolved {
			err = be.ResolveThread(ctx, th.ID)
		} else {
			err = be.UnresolveThread(ctx, th.ID)
		}
		if err != nil {
			return nil, err
		}
		return func() {
			d.editThreads(func(threads []github.Thread) []github.Thread {
				for i := range threads {
					if threads[i].ID == th.ID {
						threads[i].Resolved = resolved
					}
				}
				return threads
			})
		}, nil
	})
}

func (p *PRs) applySuggestion(d *prData, th github.Thread, code string) {
	root := p.Host.RootDir()
	target := filepath.Join(root, filepath.FromSlash(th.Path))
	oid := p.branch.Peek().OID
	switch {
	case oid == "" || oid != d.pr.HeadSHA:
		p.Host.Notify("Check out this pull request at its latest commit to apply the suggestion.")
		return
	case !fsutil.Within(root, target):
		p.Host.Notify("The suggestion is outside the project folder.")
		return
	}
	if buf := p.Host.Buffer(target); buf != nil && buf.Modified() {
		p.Host.Notify("Save or revert " + th.Path + " first, then apply the suggestion.")
		return
	}
	start, end := th.StartLine, th.Line
	if start == 0 {
		start = end
	}
	p.Act(d.busy, "Applying suggestion", "Cannot apply the suggestion", func(context.Context) (func(), error) {
		info, err := os.Stat(target)
		if err != nil {
			return nil, err
		}
		data, err := os.ReadFile(target)
		if err != nil {
			return nil, err
		}
		text, err := applySuggestionText(string(data), start, end, code)
		if err != nil {
			return nil, err
		}
		if err := os.WriteFile(target, []byte(text), info.Mode().Perm()); err != nil {
			return nil, err
		}
		return func() { p.Host.Notify("Applied the suggestion to " + th.Path) }, nil
	})
}

func (t *diffTab) lineRange() (int, int) {
	if t.state == nil {
		return 0, 0
	}
	r, ok := t.state.SelectedLines()
	if !ok {
		return 0, 0
	}
	return r.Start + 1, r.End + 1
}

func (p *PRs) linkTarget(t *diffTab) (github.Remote, string) {
	repo := p.repo
	sha := t.data.pr.HeadSHA
	if r, ok := t.state.SelectedLines(); ok && r.Side == editor.DiffOld && t.oldSHA != "" {
		sha = t.oldSHA
	}
	return repo, sha
}

func (p *PRs) linkMenu(m *ui.Menu, t *diffTab) {
	c := ui.Current()
	d := t.data
	start, end := t.lineRange()
	repo, sha := p.linkTarget(t)
	permalink := blobURL(repo, sha, t.file.Path, start, end)
	headRepo := repo
	if d.pr.HeadOwner != "" && d.pr.HeadRepo != "" {
		headRepo = github.Remote{Host: repo.Host, Owner: d.pr.HeadOwner, Name: d.pr.HeadRepo}
	}
	m.Item("Copy GitHub Permalink").OnClick(func() {
		c.WriteClipboard(permalink)
	})
	m.Item("Copy Link to Branch").Disabled(d.pr.HeadRef == "").OnClick(func() {
		c.WriteClipboard(blobURL(headRepo, d.pr.HeadRef, t.file.Path, start, end))
	})
	m.Item("Copy as Markdown").OnClick(func() {
		c.WriteClipboard(markdownPermalink(t.file.Path, start, end, permalink))
	})
	m.Item("Copy Pull Request Link").Disabled(d.pr.URL == "").OnClick(func() {
		c.WriteClipboard(d.pr.URL)
	})
	m.Separator()
	m.Item("Open Permalink on GitHub").OnClick(func() {
		openExternal(permalink)
	})
	dev, ok := devURL(repo, sha, t.file.Path, start, end)
	m.Item("Open in github.dev").Disabled(!ok).OnClick(func() {
		openExternal(dev)
	})
}

type threadSnap struct {
	thread   github.Thread
	expanded bool
	viewer   string
}

var (
	threadShape        = s.Of(s.Width(s.Fill), s.Height(s.Fill), s.Overflow(s.ClipY), s.Padding(token.GapControl.Px(), token.PadPanel.Px()), s.Gap(token.GapInline.Px()), s.BorderWidth(token.BorderWidth.Px()), s.Radius(token.RadiusCard.Px()))
	threadHeadShape    = s.Of(s.Width(s.Fill), s.Align(s.Center), s.Gap(token.GapControl.Px()))
	threadActionsShape = s.Of(s.Width(s.Fill), s.Gap(token.GapControl.Px()))
	commentShape       = s.Of(s.Width(s.Fill), s.Gap(token.GapTight.Px()))
	commentHeadShape   = s.Of(s.Width(s.Fill), s.Align(s.Center), s.Gap(token.GapRowIcon.Px()))
)

func (p *PRs) threadView(t *diffTab, a editor.DiffAnnotation) {
	id, _ := a.Key.(string)
	d := t.data
	pal := token.Of()
	ui.Column().Key(id).Style(threadShape, s.Background(pal.Layer.Panel), s.BorderColor(pal.Border.Default)).Children(func() {
		dataView(d, func() threadSnap {
			snap := threadSnap{expanded: t.expanded.Has(id), viewer: p.viewer}
			for _, th := range d.threads {
				if th.ID == id {
					snap.thread = th
				}
			}
			return snap
		}, func(v threadSnap) {
			if v.thread.ID != "" {
				p.threadBody(t, v)
			}
		})
	})
}

func (p *PRs) threadBody(t *diffTab, v threadSnap) {
	d, thread, id := t.data, v.thread, v.thread.ID
	now := p.env.Now()
	collapsed := thread.Resolved && !v.expanded
	ui.Row().Style(threadHeadShape).Children(func() {
		if thread.Resolved {
			badge.Tag("Resolved", badge.TagOptions{Tone: token.ToneSuccess})
		}
		if thread.Outdated {
			mutedTag("Outdated")
		}
		if collapsed {
			ghshared.MutedText(plural.Count(len(thread.Comments), "comment", "comments")).Style(s.Grow(1))
			ghshared.GhostButton("Show", "show-"+id).Label("Show thread").OnClick(func() { t.expanded.Add(id) })
			return
		}
		design.Spacer()
		if thread.Resolved {
			ghshared.GhostButton("Hide", "hide-"+id).Label("Hide thread").OnClick(func() { t.expanded.Delete(id) })
		}
	})
	if collapsed {
		return
	}
	for i, cm := range thread.Comments {
		p.threadComment(d, thread, i, cm, now, v.viewer)
	}
	ui.Row().Style(threadActionsShape).Children(func() {
		ghshared.SmallButton("Reply", d.busyNow).OnClick(func() { p.replyTo(d, thread) })
		if thread.Resolved {
			ghshared.SmallButton("Unresolve", d.busyNow).OnClick(func() { p.setResolved(d, thread, false) })
		} else {
			ghshared.SmallButton("Resolve", d.busyNow).OnClick(func() { p.setResolved(d, thread, true) })
		}
	})
}

func (p *PRs) threadComment(d *prData, th github.Thread, i int, cm github.Comment, now time.Time, viewer string) {
	c := ui.Current()
	own := viewer != "" && cm.Author == viewer
	suggestion, hasSuggestion := suggestionOf(cm.Body)
	ui.Column().Key(i).Style(commentShape).Children(func() {
		ui.Row().Style(commentHeadShape).Children(func() {
			badge.Avatar(cm.Author, token.AvatarSize)
			design.Text(cm.Author, token.TextStrong)
			ghshared.MutedText(ghshared.RelativeTime(now, cm.Created))
			design.Spacer()
			if cm.URL != "" {
				ghshared.GhostButton("Copy Link", "copy-"+strconv.Itoa(i)).Label("Copy link to comment by " + cm.Author).OnClick(func() { c.WriteClipboard(cm.URL) })
			}
			if hasSuggestion && th.Side == github.SideRight && !th.Outdated {
				ghshared.GhostButton("Apply Suggestion", "apply-"+strconv.Itoa(i)).Disabled(d.busyNow).OnClick(func() { p.applySuggestion(d, th, suggestion) })
			}
			if own {
				ghshared.GhostButton("Edit", "edit-"+strconv.Itoa(i)).Label("Edit comment by " + cm.Author).Disabled(d.busyNow).OnClick(func() { p.editThreadComment(d, th, cm) })
				ghshared.GhostButton("Delete", "delete-"+strconv.Itoa(i)).Label("Delete comment by " + cm.Author).Disabled(d.busyNow).OnClick(func() { p.deleteThreadComment(d, cm) })
			}
		})
		design.Text(cm.Body, token.TextBody).Selectable()
	})
}
