package prui

import (
	"fmt"
	"net/url"
	"reflect"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/plural"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/markdown"
)

const moreActionsLabel = "More"

var (
	rowShape  = style.Of(style.Width(style.Fill), style.Align(style.Center), style.Gap(token.GapControl.Px()))
	wrapShape = style.Of(style.Width(style.Fill), style.Align(style.Center), style.Wrap(true), style.Gap(token.GapInline.Px()))
	cellShape = style.Of(style.SingleLine(true), style.Grow(1), style.MinWidth(0))
	fixedCell = style.Of(style.SingleLine(true), style.Shrink(0))
)

var reactionNames = []struct{ content, label string }{
	{"THUMBS_UP", "+1"}, {"THUMBS_DOWN", "-1"}, {"LAUGH", "Laugh"}, {"HOORAY", "Hooray"},
	{"CONFUSED", "Confused"}, {"HEART", "Heart"}, {"ROCKET", "Rocket"}, {"EYES", "Eyes"},
}

func reactionLabel(content string) string {
	for _, r := range reactionNames {
		if r.content == content {
			return r.label
		}
	}
	return strings.ToLower(content)
}

func openExternal(raw string) {
	c := ui.Current()
	u, err := url.Parse(raw)
	if err != nil || (u.Scheme != "https" && u.Scheme != "http") || u.Host == "" {
		return
	}
	c.OpenURL(raw)
}

func markdownLink(pr github.PullRequest) string {
	return fmt.Sprintf("[#%d %s](%s)", pr.Number, pr.Title, pr.URL)
}

func dataView[T any](d *prData, read func() T, build func(v T)) {
	snap := ui.NewMemoFunc(func() *T {
		d.track()
		v := read()
		return &v
	}, func(a, b *T) bool { return reflect.DeepEqual(*a, *b) })
	ui.DynamicOn(snap.Get, func(v *T) { build(*v) })
}

func (d *prData) busyNow() bool {
	return d.busy.Get() != ""
}

type detailPhase int

const (
	detailFailed detailPhase = iota
	detailLoading
	detailShown
)

type detailKey struct {
	phase detailPhase
	err   error
}

func (p *PRs) detailKey(d *prData) detailKey {
	d.track()
	switch {
	case d.err != nil && !d.loaded:
		return detailKey{phase: detailFailed, err: d.err}
	case !d.loaded && d.pr.Title == "":
		return detailKey{phase: detailLoading}
	}
	return detailKey{phase: detailShown}
}

func (p *PRs) detailView(d *prData) {
	ui.Show(func() bool { return !p.Closed() }, func() {
		p.detailRefresh(d)
		detail.Page(func() {
			ui.DynamicOn(func() detailKey { return p.detailKey(d) }, func(k detailKey) {
				switch k.phase {
				case detailFailed:
					ghshared.DetailLoadFailed(d.number, k.err, func() { p.loadDetail(d) })
				case detailLoading:
					ghshared.DetailLoading(d.number)
				default:
					p.detailHeader(d)
					detail.Body("Pull request", token.PageMaxWidth, func() { p.detailBody(d) })
				}
			})
		})
	})
}

type headerKey struct {
	title   string
	number  int
	editing bool
	canEdit bool
}

func (p *PRs) detailHeader(d *prData) {
	ui.DynamicOn(func() headerKey {
		d.track()
		return headerKey{title: d.pr.Title, number: d.pr.Number, editing: d.editingTitle.Get(), canEdit: !d.hasOv || d.ov.CanUpdate}
	}, func(k headerKey) {
		o := detail.HeaderOptions{Title: k.title, Number: k.number, Busy: func() bool { return d.busyNow() || d.track().loading }}
		if k.editing {
			o.Number = 0
			o.Editor = func() {
				field.TextInput("Pull request title", d.titleDraft, field.InputOptions{AutoFocus: true, ID: "title"}).OnSubmit(func() { p.saveTitle(d, d.titleDraft.Peek()) })
				action.Button("Save Title", action.ButtonOptions{Variant: action.Primary, Small: true}).OnClick(func() { p.saveTitle(d, d.titleDraft.Peek()) })
				action.Button("Cancel", action.ButtonOptions{Variant: action.Ghost, Small: true}).OnClick(func() { d.editingTitle.Set(false) })
			}
		}
		o.Actions = func() {
			if !k.editing && k.canEdit {
				action.IconButton(icons.Edit, "Edit Title", action.IconOptions{Disabled: d.busyNow}).OnClick(func() {
					d.titleDraft.Set(k.title)
					d.editingTitle.Set(true)
				})
			}
			ui.Show(func() bool { return d.track().loading }, func() { feedback.Spinner("Refreshing") })
			action.IconButton(icons.Refresh, "Refresh", action.IconOptions{ID: "refresh"}).OnClick(func() { p.loadDetail(d) })
		}
		o.Meta = func() { p.detailMeta(d) }
		o.Toolbar = func() { p.detailActions(d) }
		detail.Header(o)
	})
}

type metaKey struct {
	state     string
	stateTone token.Tone
	author    string
	headRef   string
	baseRef   string
	when      string
	summary   string
	tone      token.Tone
}

func (p *PRs) metaKey(d *prData) metaKey {
	d.track()
	pr := d.pr
	k := metaKey{state: prStateLabel(pr), stateTone: stateTone(pr), author: pr.Author, headRef: pr.HeadRef, baseRef: pr.BaseRef, when: ghshared.RelativeTime(p.env.Now(), pr.Updated)}
	if summary := mergeSummary(d); summary != prStateMerged && summary != prStateClosed {
		k.summary, k.tone = summary, mergeSummaryTone(d)
	}
	return k
}

func (p *PRs) detailMeta(d *prData) {
	ui.DynamicOn(func() metaKey { return p.metaKey(d) }, func(k metaKey) {
		badge.Tag(k.state, badge.TagOptions{Tone: k.stateTone})
		author := k.author
		if author == "" {
			author = "unknown"
		}
		badge.Avatar(author, token.AvatarSize)
		ghshared.MetaText(author + " wants to merge")
		branchChip(k.headRef)
		ghshared.MetaText("into")
		branchChip(k.baseRef)
		if k.when != "" {
			ghshared.MetaText("Updated " + k.when)
		}
		if k.summary != "" {
			badge.Tag(k.summary, badge.TagOptions{Tone: k.tone})
		}
	})
}

func mergeSummaryTone(d *prData) token.Tone {
	switch d.ov.MergeState {
	case mergeStateClean:
		return token.ToneSuccess
	case mergeStateDirty:
		return token.ToneError
	case mergeStateBehind, mergeStateBlocked, mergeStateUnstable:
		return token.ToneWarning
	}
	return token.ToneNeutral
}

type mergeKind int

const (
	mergeNow mergeKind = iota
	mergeEnqueue
	mergeDequeue
)

type actionsKey struct {
	checkedOut bool
	open       bool
	draft      bool
	pending    bool
	noURL      bool
	merge      mergeKind
	blocked    string
}

func (p *PRs) actionsKey(d *prData) actionsKey {
	d.track()
	cur := p.current.Get().pr
	k := actionsKey{checkedOut: cur != nil && cur.Number == d.number, open: d.isOpen(), draft: d.pr.Draft, pending: d.pendingReview != "", noURL: d.pr.URL == ""}
	if !k.open {
		return k
	}
	k.blocked = d.mergeBlocked()
	switch {
	case d.hasOv && d.ov.Queue.InQueue:
		k.merge = mergeDequeue
	case d.hasOv && d.ov.Queue.Enabled:
		k.merge = mergeEnqueue
	}
	return k
}

func (p *PRs) detailActions(d *prData) {
	c := ui.Current()
	ui.DynamicOn(func() actionsKey { return p.actionsKey(d) }, func(k actionsKey) {
		label := "Checkout"
		if k.checkedOut {
			label = "Checked Out"
		}
		ghshared.SmallButton(label, func() bool { return d.busyNow() || k.checkedOut || !k.open }).OnClick(func() { p.checkoutPR(d.number, d.busy) })
		ghshared.SmallButton("Open on GitHub", func() bool { return k.noURL }).OnClick(func() { openExternal(d.pr.URL) })
		ghshared.SmallButton("Copy Link", func() bool { return k.noURL }).OnClick(func() { c.WriteClipboard(d.pr.URL) })
		if !k.open {
			return
		}
		if k.draft {
			ghshared.SmallButton("Mark Ready for Review", d.busyNow).OnClick(func() { p.markReady(d) })
		}
		p.mergeButton(d, k)
		if k.pending {
			action.Button("Submit Review", action.ButtonOptions{Variant: action.Primary, Small: true, Disabled: d.busyNow}).OnClick(func() { p.openReviewDialog(d, 0) })
			ghshared.SmallButton("Discard Review", d.busyNow).OnClick(func() { p.discardReview(d) })
		}
		ghshared.SmallButton("Approve", d.busyNow).OnClick(func() { p.openReviewDialog(d, 1) })
		ghshared.SmallButton("Request Changes", d.busyNow).OnClick(func() { p.openReviewDialog(d, 2) })
		ghshared.SmallButton("Comment", d.busyNow).OnClick(func() { p.openReviewDialog(d, 0) })
	})
	action.MenuButton(moreActionsLabel, action.ButtonOptions{Small: true, Disabled: d.busyNow, ID: "more"}, func(m *ui.Menu) { p.moreMenu(m, d) }).Label("More Actions")
	ui.DynamicOn(d.busy.Get, func(status string) {
		if status != "" {
			feedback.Spinner(status)
			ghshared.MutedText(status + "...")
		}
	})
}

func (p *PRs) mergeButton(d *prData, k actionsKey) {
	blocked := func() bool { return k.blocked != "" || d.busyNow() }
	var b ui.Element
	switch k.merge {
	case mergeDequeue:
		ghshared.SmallButton("Remove from Merge Queue", d.busyNow).OnClick(func() { p.dequeue(d) })
		return
	case mergeEnqueue:
		b = ghshared.SmallButton("Add to Merge Queue", blocked).OnClick(func() { p.enqueue(d) })
	default:
		b = ghshared.SmallButton("Merge", blocked).OnClick(func() { p.openMergeDialog(d) })
	}
	if k.blocked != "" {
		b.Tooltip(k.blocked)
	}
}

func (p *PRs) moreMenu(m *ui.Menu, d *prData) {
	c := ui.Current()
	pr := d.pr
	open := d.isOpen()
	canEdit := !d.hasOv || d.ov.CanUpdate
	m.Item("Copy Pull Request Link").OnClick(func() {
		c.WriteClipboard(pr.URL)
	})
	m.Item("Copy as Markdown Link").OnClick(func() {
		c.WriteClipboard(markdownLink(pr))
	})
	m.Separator()
	m.Item("Edit Description...").Disabled(!canEdit).OnClick(func() {
		p.openBodyEditor(d)
	})
	m.Item("Request Review...").Disabled(!open).OnClick(func() {
		p.openReviewerPicker(d)
	})
	m.Item("Edit Assignees...").Disabled(!canEdit).OnClick(func() {
		p.openAssigneePicker(d)
	})
	m.Item("Edit Labels...").Disabled(!canEdit).OnClick(func() {
		p.openLabelPicker(d)
	})
	m.Item("Set Milestone...").Disabled(!canEdit).OnClick(func() {
		p.openMilestonePicker(d)
	})
	m.Separator()
	m.Item("Convert to Draft").Disabled(!open || pr.Draft).OnClick(func() {
		p.convertToDraft(d)
	})
	m.Item("Update Branch").Disabled(!open || !d.hasOv || d.ov.MergeState != mergeStateBehind).OnClick(func() {
		p.updateBranch(d)
	})
	switch {
	case d.hasOv && d.ov.AutoMerge != nil:
		m.Item("Disable Auto-Merge").Disabled(!d.ov.CanDisableAutoMerge).OnClick(func() {
			p.disableAutoMerge(d)
		})
	default:
		m.Item("Enable Auto-Merge...").Disabled(!open || !d.hasOv || !d.ov.CanEnableAutoMerge).OnClick(func() {
			p.openAutoMergeDialog(d)
		})
	}
	m.Separator()
	if open {
		m.Item("Close Pull Request").OnClick(func() {
			p.setState(d, github.StateClosed)
		})
	} else if !pr.Merged {
		m.Item("Reopen Pull Request").OnClick(func() {
			p.setState(d, github.StateOpen)
		})
	}
	m.Item("Revert Pull Request").Disabled(!pr.Merged).OnClick(func() {
		p.revert(d)
	})
	m.Item("Delete Branch").Disabled(open).OnClick(func() {
		p.deleteBranch(d)
	})
}

type descriptionKey struct {
	body    string
	canEdit bool
}

func (p *PRs) detailBody(d *prData) {
	ui.DynamicOn(func() string { return strings.Join(d.track().partErrs, "; ") }, func(errs string) {
		if errs != "" {
			feedback.Notice(feedback.NoticeOptions{Tone: token.ToneWarning, Text: "Some details could not be loaded: " + errs, Action: ghshared.RetryLabel, OnAction: func() { p.loadDetail(d) }})
		}
	})
	p.descriptionCard(d)
	p.peopleCard(d)
	p.checksCard(d)
	p.filesCard(d)
	p.sinceCard(d)
	p.commitsCard(d)
	p.timelineCard(d)
	ghshared.CommentBox(d.draft, d.busy.Get, func() { p.postComment(d) })
}

func (p *PRs) descriptionCard(d *prData) {
	ui.DynamicOn(func() descriptionKey {
		d.track()
		return descriptionKey{body: d.pr.Body, canEdit: !d.hasOv || d.ov.CanUpdate}
	}, func(k descriptionKey) {
		var actions func()
		if k.canEdit {
			actions = func() {
				ghshared.SmallButton("Edit Description", d.busyNow).OnClick(func() { p.openBodyEditor(d) })
			}
		}
		detail.Card("Description", detail.CardOptions{Actions: actions}, func() {
			if strings.TrimSpace(k.body) == "" {
				ghshared.MutedText("No description provided.")
				return
			}
			markdown.View(k.body, &d.md)
		})
	})
}

type peopleData struct {
	reviewers    []string
	assignees    []string
	labels       []string
	milestone    string
	hasMilestone bool
	linked       []LinkedIssue
	canEdit      bool
}

func peopleOf(d *prData) peopleData {
	states := latestReviewStates(d.reviews)
	names := slices.Clone(d.pr.Reviewers)
	for author := range states {
		if !slices.Contains(names, author) {
			names = append(names, author)
		}
	}
	slices.Sort(names)
	reviewers := make([]string, len(names))
	for i, name := range names {
		reviewers[i] = name + " requested"
		if state, ok := states[name]; ok {
			reviewers[i] = name + " " + reviewStateLabel(state)
		}
	}
	pd := peopleData{reviewers: reviewers, assignees: slices.Clone(d.ov.Assignees), labels: slices.Clone(d.pr.Labels), linked: slices.Clone(d.ov.Linked), canEdit: (!d.hasOv || d.ov.CanUpdate) && d.isOpen()}
	if d.ov.Milestone != nil {
		pd.milestone, pd.hasMilestone = d.ov.Milestone.Title, true
	}
	return pd
}

func (p *PRs) peopleCard(d *prData) {
	dataView(d, func() peopleData { return peopleOf(d) }, func(v peopleData) {
		edit := func(label string, onClick func()) func() {
			if !v.canEdit {
				return nil
			}
			return func() { ghshared.SmallButton(label, d.busyNow).OnClick(onClick) }
		}
		none := func(text string) { ghshared.MutedText(text) }
		detail.Card("Reviewers and Labels", detail.CardOptions{}, func() {
			detail.Property("Reviewers", func() {
				if len(v.reviewers) == 0 {
					none("None requested")
				}
				for _, text := range v.reviewers {
					mutedTag(text)
				}
			}, edit("Request Review", func() { p.openReviewerPicker(d) }))
			detail.Property("Assignees", func() {
				if len(v.assignees) == 0 {
					none("None")
				}
				for _, a := range v.assignees {
					mutedTag(a)
				}
			}, edit("Edit Assignees", func() { p.openAssigneePicker(d) }))
			detail.Property("Labels", func() {
				if len(v.labels) == 0 {
					none("None")
				}
				for _, name := range v.labels {
					mutedTag(name)
				}
			}, edit("Edit Labels", func() { p.openLabelPicker(d) }))
			detail.Property("Milestone", func() {
				if !v.hasMilestone {
					none("None")
					return
				}
				mutedTag(v.milestone)
			}, edit("Set Milestone", func() { p.openMilestonePicker(d) }))
			if len(v.linked) > 0 {
				detail.Property("Closes", func() {
					for _, issue := range v.linked {
						ghshared.GhostButton(fmt.Sprintf("#%d %s", issue.Number, issue.Title), "linked").Label(fmt.Sprintf("Open issue #%d", issue.Number)).OnClick(func() { openExternal(issue.URL) })
					}
				}, nil)
			}
		})
	})
}

func (p *PRs) checksCard(d *prData) {
	dataView(d, func() []checkRow { return slices.Clone(d.checks) }, func(checks []checkRow) {
		plain := make([]github.Check, len(checks))
		for i, chk := range checks {
			plain[i] = chk.Check
		}
		detail.Card("Checks", detail.CardOptions{Count: len(checks)}, func() {
			if len(checks) == 0 {
				ghshared.MutedText("No checks reported for this commit.")
				return
			}
			ghshared.MutedText(fmt.Sprintf("%d of %d checks passed", countChecks(plain), len(checks)))
			for i, chk := range checks {
				ui.Row().Key(i).Style(rowShape).Children(func() {
					checkIcon(checkOutcome(chk.Check))
					design.Text(chk.Name, token.TextBody).Style(cellShape)
					if chk.Required {
						mutedTag("Required")
					}
					if chk.Conclusion != "" {
						ghshared.MutedText(chk.Conclusion).Style(style.Shrink(0))
					} else {
						ghshared.MutedText(chk.Status).Style(style.Shrink(0))
					}
					p.checkButtons(d, chk)
				})
			}
		})
	})
}

func (p *PRs) checkButtons(d *prData, chk checkRow) {
	if chk.URL != "" {
		ghshared.GhostButton("Details", "details-"+chk.Name).Label("Details for " + chk.Name).OnClick(func() { openExternal(chk.URL) })
	}
	if chk.JobID > 0 && chk.Status != "queued" {
		ghshared.GhostButton("View Logs", "logs-"+chk.Name).Label("View logs of " + chk.Name).OnClick(func() { p.openLogs(d, chk) })
	}
	if chk.RunID <= 0 {
		return
	}
	switch outcome := checkOutcome(chk.Check); {
	case outcome == checkFailure && chk.Conclusion == "action_required":
		ghshared.GhostButton("Approve Run", "approve-"+chk.Name).Label("Approve run of " + chk.Name).OnClick(func() { p.runAction(d, chk, actionApprove) })
	case outcome == checkFailure:
		ghshared.GhostButton("Re-run", "rerun-"+chk.Name).Label("Re-run " + chk.Name).OnClick(func() { p.runAction(d, chk, actionRerunFailed) })
	case outcome == checkPending:
		ghshared.GhostButton("Cancel", "cancel-"+chk.Name).Label("Cancel " + chk.Name).OnClick(func() { p.runAction(d, chk, actionCancel) })
	}
}

func (d *prData) hideViewedCheckbox() {
	action.Checkbox("Hide viewed", d.hideViewed, action.ChoiceOptions{ID: "hide-viewed"})
}

type fileRow struct {
	github.PRFile
	viewed   bool
	canView  bool
	comments int
}

type filesData struct {
	rows        []fileRow
	total       int
	viewedCount int
	additions   int
	deletions   int
	showHide    bool
}

func filesOf(d *prData) filesData {
	visible := d.visibleFiles()
	fd := filesData{total: len(d.files), viewedCount: d.viewedCount(), additions: d.pr.Additions, deletions: d.pr.Deletions}
	fd.showHide = fd.viewedCount > 0 || d.hideViewed.Get()
	for _, f := range visible {
		fd.rows = append(fd.rows, fileRow{PRFile: f, viewed: d.viewed[f.Path], canView: d.pr.NodeID != "", comments: d.commentCount(f.Path)})
	}
	return fd
}

func (p *PRs) filesCard(d *prData) {
	dataView(d, func() filesData { return filesOf(d) }, func(v filesData) {
		var actions func()
		if v.showHide {
			actions = d.hideViewedCheckbox
		}
		detail.Card("Changed files", detail.CardOptions{Count: v.total, Actions: actions}, func() {
			if v.total == 0 {
				ghshared.MutedText("No changes.")
				return
			}
			ghshared.MutedText(fmt.Sprintf("+%d -%d across %s, %d viewed. Select a file to open its diff.", v.additions, v.deletions, plural.Count(v.total, "file", "files"), v.viewedCount))
			p.fileList(d, v.rows, diffSpec{mode: modePR}, "Changed files", d.fileSel)
		})
	})
}

type sinceData struct {
	files []fileRow
	sha   string
}

func (p *PRs) sinceCard(d *prData) {
	dataView(d, func() sinceData {
		sd := sinceData{sha: d.sinceSHA}
		for _, f := range d.since {
			sd.files = append(sd.files, fileRow{PRFile: f})
		}
		return sd
	}, func(v sinceData) {
		if len(v.files) == 0 {
			return
		}
		detail.Card("Changes since your last review", detail.CardOptions{Count: len(v.files)}, func() {
			ghshared.MutedText("Compared with commit " + shortSHA(v.sha) + ", the one you last reviewed.")
			p.fileList(d, v.files, diffSpec{mode: modeSince, oldRef: v.sha}, "Changes since last review", d.sinceSel)
		})
	})
}

func (p *PRs) fileList(d *prData, files []fileRow, spec diffSpec, label string, selected *ui.Signal[string]) {
	if len(files) == 0 {
		ghshared.MutedText("Every file is marked as viewed.")
		return
	}
	rows := min(len(files), token.ListRowsMax)
	ui.Column().Style(style.Width(style.Fill), style.Height(float32(rows)*token.RowHeight.Px()), style.NoShrink(true)).Children(func() {
		list.View(files, func(f fileRow) string { return f.Path }, list.ViewOptions[fileRow, string]{Label: label, RowLabel: func(f fileRow) string { return f.Path }, Select: selected}, func(f fileRow) list.Item {
			it := list.Item{
				Label:       f.Path,
				Git:         fileGitStatus(f.Status),
				OnClick:     func() { p.openDiff(d, f.PRFile, spec) },
				Description: fmt.Sprintf("+%d -%d", f.Additions, f.Deletions),
			}
			if f.comments > 0 && spec.mode == modePR {
				it.Count = f.comments
			}
			if spec.mode == modePR && f.canView {
				it.Leading = func() { p.viewedBox(d, f.Path, f.viewed) }
			}
			return it
		}).OnActivate(func(f fileRow) { p.openDiff(d, f.PRFile, spec) })
	})
}

func (p *PRs) commitsCard(d *prData) {
	dataView(d, func() []github.Commit { return slices.Clone(d.commits) }, func(commits []github.Commit) {
		detail.Card("Commits", detail.CardOptions{Count: len(commits)}, func() {
			if len(commits) == 0 {
				ghshared.MutedText("No commits.")
				return
			}
			now := p.env.Now()
			for i, cm := range commits {
				ui.Row().Key(i).Style(rowShape).Children(func() {
					token.TextMono.Apply(ui.Text(shortSHA(cm.SHA))).Style(style.TextColor(token.Of().Text.Secondary), style.Shrink(0))
					design.Text(firstLine(cm.Message), token.TextBody).Style(cellShape)
					ghshared.MutedText(cm.Author).Style(fixedCell)
					ghshared.MutedText(ghshared.RelativeTime(now, cm.Date)).Style(style.Shrink(0))
					if cm.URL != "" {
						ghshared.GhostButton("Open", "commit-"+cm.SHA).Label("Open commit " + shortSHA(cm.SHA)).OnClick(func() { openExternal(cm.URL) })
					}
				})
			}
		})
	})
}

func firstLine(s string) string {
	line, _, _ := strings.Cut(s, "\n")
	return line
}

func eventSentence(e TimelineEvent) string {
	switch e.Kind {
	case "LabeledEvent":
		return "added the " + e.Detail + " label"
	case "UnlabeledEvent":
		return "removed the " + e.Detail + " label"
	case "AssignedEvent":
		return "assigned " + e.Detail
	case "UnassignedEvent":
		return "unassigned " + e.Detail
	case "ReviewRequestedEvent":
		return "requested a review from " + e.Detail
	case "ReviewRequestRemovedEvent":
		return "removed the review request for " + e.Detail
	case "HeadRefForcePushedEvent":
		return "force-pushed the branch (" + e.Detail + ")"
	case "MergedEvent":
		return "merged commit " + e.Detail
	case "ClosedEvent":
		return "closed this pull request"
	case "ReopenedEvent":
		return "reopened this pull request"
	case "ReadyForReviewEvent":
		return "marked this pull request as ready for review"
	case "ConvertToDraftEvent":
		return "marked this pull request as a draft"
	case "AutoMergeEnabledEvent":
		return "enabled auto-merge"
	case "AutoMergeDisabledEvent":
		return "disabled auto-merge"
	case "RenamedTitleEvent":
		return "changed the title from " + e.Detail
	case "HeadRefDeletedEvent":
		return "deleted the branch " + e.Detail
	}
	return strings.ToLower(e.Kind)
}

func (p *PRs) timelineCard(d *prData) {
	dataView(d, func() []TimelineEvent { return slices.Clone(d.timeline) }, func(events []TimelineEvent) {
		detail.Card("Conversation", detail.CardOptions{Count: len(events)}, func() {
			if len(events) == 0 {
				ghshared.MutedText("No activity yet.")
				return
			}
			now := p.env.Now()
			for i, e := range events {
				if !e.isComment() && !e.isReview() {
					detail.Activity(e.Actor, eventSentence(e), ghshared.RelativeTime(now, e.Time))
					continue
				}
				p.commentView(d, i, e, now)
			}
		})
	})
}

func (p *PRs) commentView(d *prData, i int, e TimelineEvent, now time.Time) {
	c := ui.Current()
	verb := "commented"
	if e.isReview() {
		verb = reviewStateLabel(e.State)
	}
	o := detail.CommentOptions{Author: e.Actor, Verb: verb, Time: ghshared.RelativeTime(now, e.Time)}
	o.Actions = func() {
		if e.URL != "" {
			ghshared.GhostButton("Copy Link", "copy-"+strconv.Itoa(i)).Label("Copy link to comment by " + e.Actor).OnClick(func() { c.WriteClipboard(e.URL) })
		}
		if e.isComment() && e.CanEdit {
			ghshared.GhostButton("Edit", "edit-"+strconv.Itoa(i)).Label("Edit comment by " + e.Actor).Disabled(d.busyNow).OnClick(func() { p.editComment(d, e) })
		}
		if e.isComment() && e.CanDelete {
			ghshared.GhostButton("Delete", "delete-"+strconv.Itoa(i)).Label("Delete comment by " + e.Actor).Disabled(d.busyNow).OnClick(func() { p.deleteComment(d, e) })
		}
	}
	detail.Comment(o, func() {
		if strings.TrimSpace(e.Body) != "" {
			markdown.View(e.Body, &d.md)
		}
		if e.isComment() {
			p.reactionBar(d, e)
		}
	})
}

func (p *PRs) reactionBar(d *prData, e TimelineEvent) {
	ui.Row().Style(wrapShape).Children(func() {
		for _, r := range e.Reactions {
			if r.Count == 0 {
				continue
			}
			variant := action.Secondary
			if r.Viewer {
				variant = action.Primary
			}
			label := reactionLabel(r.Content)
			action.Button(fmt.Sprintf("%s %d", label, r.Count), action.ButtonOptions{Variant: variant, Small: true, Disabled: d.busyNow, ID: "reaction-" + r.Content}).
				Label(label + " reaction").OnClick(func() { p.react(d, e, r.Content) })
		}
		action.MenuButton("React", action.ButtonOptions{Variant: action.Ghost, Small: true, Disabled: d.busyNow, ID: "react"}, func(m *ui.Menu) {
			for _, r := range reactionNames {
				action.Item(m, r.label, action.ItemOptions{}).OnClick(func() { p.react(d, e, r.content) })
			}
		}).Label("Add Reaction")
	})
}
