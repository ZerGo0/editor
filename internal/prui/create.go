package prui

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/ZerGo0/editor/internal/plural"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	createViewTitle  = "Create Pull Request"
	createBodyLines  = 8
	templateMaxBytes = 64 << 10
	compareListRows  = 8
)

var templatePaths = []string{
	".github/pull_request_template.md",
	".github/PULL_REQUEST_TEMPLATE.md",
	"docs/pull_request_template.md",
	"pull_request_template.md",
	"PULL_REQUEST_TEMPLATE.md",
}

var autoMergeChoices = []string{"Do not enable auto-merge", "Auto-merge with a merge commit", "Auto-merge with squash", "Auto-merge with rebase"}

var autoMergeMethods = []string{"", github.MergeMethodMerge, github.MergeMethodSquash, github.MergeMethodRebase}

type compareState struct {
	base    string
	loading bool
	err     error
	files   []github.PRFile
	commits []string
}

type createForm struct {
	title          *ui.Signal[string]
	body           *ui.Signal[string]
	base           *ui.Signal[string]
	autoMergeLabel *ui.Signal[string]
	draft          *ui.Signal[bool]
	assignMe       *ui.Signal[bool]
	reviewers      *ui.Signal[[]string]
	labels         *ui.Signal[[]string]
	assignees      *ui.Signal[[]string]
	milestone      *ui.Signal[string]
	bases          *ui.Signal[[]string]
	loading        *ui.Signal[bool]
	err            *ui.Signal[error]
	busy           *ui.Signal[string]
	pushNeed       *ui.Signal[bool]
	cmp            *ui.Signal[compareState]
	gen            int
	branch         branchInfo
	typedBody      bool
	cmpGen         int
	milestones     map[string]int
}

func (p *PRs) openCreate() {
	if p.Phase() != ghshared.PhaseReady {
		p.Host.Notify(p.StateMessage(p.repo.Host).Title)
		return
	}
	branch := p.branch.Peek()
	if branch.Name == "" {
		p.Host.Notify("Check out a branch before creating a pull request.")
		return
	}
	f := p.createForm.Peek()
	if f == nil || f.branch.Name != branch.Name {
		p.createForm.Set(p.newCreateForm())
	}
	p.Host.OpenView(createViewID, createViewTitle, func() { p.createView() })
}

func (p *PRs) newCreateForm() *createForm {
	f := &createForm{
		title:          ui.NewSignal(p.branch.Peek().Subject),
		body:           ui.NewSignal(""),
		base:           ui.NewSignal(""),
		autoMergeLabel: ui.NewSignal(autoMergeChoices[0]),
		draft:          ui.NewSignal(false),
		assignMe:       ui.NewSignal(false),
		reviewers:      ui.NewSignalFunc[[]string](nil, nil),
		labels:         ui.NewSignalFunc[[]string](nil, nil),
		assignees:      ui.NewSignalFunc[[]string](nil, nil),
		milestone:      ui.NewSignal(""),
		bases:          ui.NewSignalFunc[[]string](nil, nil),
		loading:        ui.NewSignal(false),
		err:            ui.NewSignalFunc[error](nil, nil),
		busy:           ui.NewSignal(""),
		pushNeed:       ui.NewSignal(false),
		cmp:            ui.NewSignalFunc(compareState{}, nil),
		milestones:     map[string]int{},
	}
	p.loadCreateBases(f)
	p.loadTemplate(f)
	return f
}

func (p *PRs) branchUpdated() {
	f := p.createForm.Peek()
	name := p.branch.Peek().Name
	if f == nil || f.branch.Name == name {
		return
	}
	p.createForm.Set(nil)
	if name != "" {
		p.createForm.Set(p.newCreateForm())
	}
}

func readTemplate(root string) string {
	for _, rel := range templatePaths {
		data, err := os.ReadFile(filepath.Join(root, filepath.FromSlash(rel)))
		if err == nil && len(data) <= templateMaxBytes {
			return string(data)
		}
	}
	return ""
}

func (p *PRs) loadTemplate(f *createForm) {
	root := p.Host.RootDir()
	applog.Go(func() {
		text := readTemplate(root)
		p.Post(func() {
			if text != "" && !f.typedBody && f.body.Peek() == "" {
				f.body.Set(text)
			}
		})
	})
}

func (p *PRs) targetRemote() string {
	return ghshared.RemoteNameFor(p.remotes, p.repo)
}

func (p *PRs) loadCreateBases(f *createForm) {
	f.gen++
	gen := f.gen
	f.loading.Set(true)
	f.err.Set(nil)
	branch := p.branch.Peek()
	f.branch = branch
	local := p.local
	remote := p.targetRemote()
	applog.Go(func() {
		branches, err := local.Branches(p.Ctx)
		var bases []string
		if err == nil {
			bases = remoteBranchNames(branches, remote, branch.HeadRef)
		}
		p.Post(func() {
			if gen != f.gen {
				return
			}
			f.loading.Set(false)
			f.err.Set(err)
			f.bases.Set(bases)
			f.pushNeed.Set(branch.Upstream == "")
			if len(bases) > 0 && !slices.Contains(bases, f.base.Peek()) {
				f.base.Set(bases[0])
			}
		})
	})
}

func (p *PRs) loadCompare(f *createForm) {
	f.cmpGen++
	gen := f.cmpGen
	base := f.base.Peek()
	f.cmp.Set(compareState{base: base, loading: true})
	local, be, repo, branch := p.local, p.be, p.repo, f.branch
	remote := p.targetRemote()
	pushed := branch.Upstream != ""
	applog.Go(func() {
		var subjects []string
		var files []github.PRFile
		var err error
		if cmp, cmpErr := local.CompareBranches(p.Ctx, branch.Name, remote+"/"+base); cmpErr == nil {
			for _, c := range cmp.AOnly {
				subjects = append(subjects, c.Subject)
			}
		} else {
			err = cmpErr
		}
		if err == nil && pushed {
			var c Comparison
			if c, err = be.Compare(p.Ctx, repo, base, headSpec(repo, branch)); err == nil {
				files = c.Files
			}
		}
		p.Post(func() {
			if gen != f.cmpGen {
				return
			}
			f.cmp.Set(compareState{base: base, err: err, commits: subjects, files: files})
		})
	})
}

func (f *createForm) blocked() string {
	switch {
	case f.loading.Get():
		return "Loading branches."
	case trimmed(f.title.Get()) == "":
		return "Enter a title."
	case f.base.Get() == "":
		return "Choose a base branch."
	case f.base.Get() == f.branch.HeadRef:
		return "The base branch must differ from the branch being compared."
	}
	return ""
}

func (p *PRs) submitCreate(f *createForm) {
	if f.blocked() != "" {
		return
	}
	be, local, repo, branch := p.be, p.local, p.repo, f.branch
	remote := branch.Remote
	if remote == "" {
		remote = p.targetRemote()
	}
	opts := github.CreateOptions{Title: trimmed(f.title.Peek()), Body: f.body.Peek(), Head: headSpec(repo, branch), Base: f.base.Peek(), Draft: f.draft.Peek()}
	push := f.pushNeed.Peek()
	reviewers, labels, assignees := slices.Clone(f.reviewers.Peek()), slices.Clone(f.labels.Peek()), slices.Clone(f.assignees.Peek())
	if f.assignMe.Peek() && p.viewer != "" && !slices.Contains(assignees, p.viewer) {
		assignees = append(assignees, p.viewer)
	}
	milestone := f.milestones[f.milestone.Peek()]
	autoMethod := autoMergeMethodFor(f.autoMergeLabel.Peek())
	p.Act(f.busy, "Creating pull request", "Cannot create pull request", func(ctx context.Context) (func(), error) {
		if push {
			if err := local.Push(ctx, git.PushOptions{Remote: remote, Branch: branch.Name, SetUpstream: true}); err != nil {
				return nil, fmt.Errorf("push %s: %w", branch.Name, err)
			}
		}
		pr, err := be.Create(ctx, repo, opts)
		if err != nil {
			return nil, err
		}
		var warnings []string
		warn := func(what string, err error) {
			if err != nil {
				warnings = append(warnings, fmt.Sprintf("%s: %s", what, ghshared.ErrorText(err)))
			}
		}
		if len(reviewers) > 0 {
			warn("reviewers", be.RequestReviewers(ctx, repo, pr.Number, reviewers, nil))
		}
		if len(labels) > 0 || len(assignees) > 0 || milestone > 0 {
			edit := github.IssueEdit{}
			if len(labels) > 0 {
				edit.Labels = &labels
			}
			if len(assignees) > 0 {
				edit.Assignees = &assignees
			}
			if milestone > 0 {
				edit.Milestone = &milestone
			}
			_, err := be.EditIssue(ctx, repo, pr.Number, edit)
			warn("labels, assignees or milestone", err)
		}
		if autoMethod != "" {
			warn("auto-merge", be.SetAutoMerge(ctx, pr.NodeID, autoMethod, true))
		}
		return func() {
			p.createForm.Set(nil)
			p.Host.CloseView(createViewID)
			p.current.Set(currentPR{pr: &pr, loaded: true, gen: p.current.Peek().gen + 1})
			upstream := p.branch.Peek()
			upstream.Upstream = remote + "/" + branch.Name
			p.branch.Set(upstream)
			p.Host.Notify(fmt.Sprintf("Created #%d", pr.Number))
			p.openPR(pr.Number, &pr)
			if len(warnings) > 0 {
				p.Host.ShowError(fmt.Sprintf("#%d was created, but some settings failed", pr.Number), fmt.Errorf("%s", strings.Join(warnings, "; ")))
			}
		}, nil
	})
}

func (p *PRs) createView() {
	ui.Show(func() bool { return !p.Closed() }, func() {
		detail.Page(func() {
			detail.Body(createViewTitle, token.FormMaxWidth, func() {
				design.Text(createViewTitle, token.TextHeading)
				ui.DynamicOn(p.createForm.Get, func(f *createForm) {
					if f == nil {
						ghshared.MutedText("Check out a branch, then open this view again.")
						return
					}
					p.createFields(f)
				})
			})
		})
	})
}

var (
	compareRowShape = style.Of(style.Width(style.Fill), style.Align(style.Center), style.Wrap(true), style.Gap(token.GapControl.Px()))
	footerRowShape  = style.Of(style.Width(style.Fill), style.Align(style.Center), style.Justify(style.End), style.Gap(token.GapControl.Px()))
	switchRowShape  = style.Of(style.Width(style.Fill), style.Align(style.Center), style.Wrap(true), style.Gap(token.GapSection.Px()))
	fileRowShape    = style.Of(style.Width(style.Fill), style.Align(style.Center), style.Gap(token.GapControl.Px()))
)

func (p *PRs) createFields(f *createForm) {
	head := f.branch.Name
	ui.Row().Style(compareRowShape).Children(func() {
		ghshared.MetaText("Compare")
		branchChip(head)
		ghshared.MetaText("into")
		ui.Dynamic(func() {
			if f.loading.Get() {
				feedback.Spinner("Loading branches")
			} else if bases := f.bases.Get(); len(bases) > 0 {
				action.Select("Base branch", f.base, ghshared.Options(bases), action.SelectOptions{ID: "base"})
			}
		})
	})
	ui.Dynamic(func() {
		if err := f.err.Get(); err != nil {
			ghshared.ErrorNotice(err, func() { p.loadCreateBases(f) })
		} else if !f.loading.Get() && len(f.bases.Get()) == 0 {
			feedback.Notice(feedback.NoticeOptions{Tone: token.ToneWarning, Text: "No remote branches found. Fetch the remote, then retry.", Action: ghshared.RetryLabel, OnAction: func() { p.loadCreateBases(f) }})
		}
	})
	detail.Field("Title", func() {
		field.TextInput("Title", f.title, field.InputOptions{Placeholder: "Pull request title", ID: "title"})
	})
	detail.Field("Description", func() {
		field.TextArea("Description", f.body, field.AreaOptions{Placeholder: "Describe the changes (Markdown is supported)", MinLines: createBodyLines, ID: "body"}).OnChange(func() { f.typedBody = true })
	})
	p.createMetadata(f)
	p.createCompare(f)
	ui.Show(f.pushNeed, func() {
		ghshared.MutedText("This branch has no upstream. It will be pushed to " + p.targetRemote() + " first.")
	})
	ui.Row().Style(footerRowShape).Children(func() {
		ghshared.CreateFooter(f.busy.Get, f.blocked).OnClick(func() { p.submitCreate(f) })
	})
}

func (p *PRs) createMetadata(f *createForm) {
	line := func(title, edit string, onClick func(), values func() []string) {
		detail.Property(title, func() {
			ui.Dynamic(func() {
				vs := values()
				if len(vs) == 0 {
					ghshared.MutedText("None")
				}
				for _, v := range vs {
					mutedTag(v)
				}
			})
		}, func() { ghshared.SmallButton(edit, nil).OnClick(onClick) })
	}
	line("Reviewers", "Choose Reviewers", func() { p.pickFormUsers("Reviewers", f.reviewers) }, f.reviewers.Get)
	line("Assignees", "Choose Assignees", func() { p.pickFormUsers("Assignees", f.assignees) }, f.assignees.Get)
	line("Labels", "Choose Labels", func() { p.pickFormLabels(f) }, f.labels.Get)
	line("Milestone", "Choose Milestone", func() { p.pickFormMilestone(f) }, func() []string {
		if m := f.milestone.Get(); m != "" {
			return []string{m}
		}
		return nil
	})
	ui.Row().Style(switchRowShape).Children(func() {
		action.Switch("Create as draft", f.draft, action.ChoiceOptions{ID: "draft"})
		action.Checkbox("Assign to me", f.assignMe, action.ChoiceOptions{ID: "assign-me"})
	})
	detail.Property("Auto-merge", func() {
		action.Select("Auto-merge", f.autoMergeLabel, ghshared.Options(autoMergeChoices), action.SelectOptions{ID: "auto-merge"})
	}, nil)
}

func (p *PRs) pickFormUsers(title string, target *ui.Signal[[]string]) {
	p.openPicker(title, "Choose", false, target.Peek(), p.loadUsers, func(_ context.Context, selected []string) (func(), error) {
		return func() { target.Set(selected) }, nil
	})
}

func (p *PRs) pickFormLabels(f *createForm) {
	repo := p.repo
	p.openPicker("Labels", "Choose", false, f.labels.Peek(), p.loadLabelNames(repo), func(_ context.Context, selected []string) (func(), error) {
		return func() { f.labels.Set(selected) }, nil
	})
}

func (p *PRs) pickFormMilestone(f *createForm) {
	repo := p.repo
	numbers := map[string]int{}
	var current []string
	if m := f.milestone.Peek(); m != "" {
		current = []string{m}
	}
	p.openPicker("Milestone", "Choose", true, current, p.loadMilestoneTitles(repo, numbers), func(_ context.Context, selected []string) (func(), error) {
		return func() {
			f.milestone.Set("")
			if len(selected) > 0 {
				f.milestones[selected[0]] = numbers[selected[0]]
				f.milestone.Set(selected[0])
			}
		}, nil
	})
}

func (p *PRs) createCompare(f *createForm) {
	ui.Watch(func() bool {
		base, cmp := f.base.Get(), f.cmp.Get()
		return base != "" && base != cmp.base && !cmp.loading && base != f.branch.HeadRef
	}, func(need, _ bool) {
		if need {
			p.loadCompare(f)
		}
	})
	ui.Dynamic(func() {
		base, cmp, pushNeed := f.base.Get(), f.cmp.Get(), f.pushNeed.Get()
		detail.Card("Changes", detail.CardOptions{Count: len(cmp.files)}, func() {
			switch {
			case base == "":
				ghshared.MutedText("Choose a base branch to see the changes.")
				return
			case cmp.loading:
				compareSkeleton()
				return
			case cmp.err != nil:
				ghshared.ErrorNotice(cmp.err, func() { p.loadCompare(f) })
				return
			}
			ghshared.MutedText(fmt.Sprintf("%s ahead of %s", plural.Count(len(cmp.commits), "commit", "commits"), base))
			for i, s := range cmp.commits[:min(len(cmp.commits), compareListRows)] {
				design.Text(s, token.TextBody).Key(i).Style(style.SingleLine(true))
			}
			if pushNeed {
				ghshared.MutedText("Push the branch to list the changed files.")
				return
			}
			for _, file := range cmp.files[:min(len(cmp.files), compareListRows)] {
				compareFileRow(file).Key(file.Path)
			}
			if len(cmp.files) > compareListRows {
				ghshared.MutedText("and " + plural.Count(len(cmp.files)-compareListRows, "more file", "more files"))
			}
		})
	})
}

func compareFileRow(file github.PRFile) ui.Element {
	return ui.Row().Style(fileRowShape).Children(func() {
		badge.Decoration(fileGitStatus(file.Status))
		design.Text(file.Path, token.TextBody).Style(style.SingleLine(true), style.Grow(1), style.MinWidth(0))
		ghshared.MutedText(fmt.Sprintf("+%d -%d", file.Additions, file.Deletions)).Style(style.NoShrink(true))
	})
}

const compareSkeletonWords = 4

func compareSkeleton() {
	feedback.Skeleton("Comparing", func() {
		ghshared.MutedText(feedback.Placeholder(0, compareSkeletonWords))
		for i := range compareListRows {
			design.Text(feedback.Placeholder(i, compareSkeletonWords), token.TextBody).Key(i).Style(style.SingleLine(true))
		}
		for i := range compareListRows {
			compareFileRow(github.PRFile{Path: feedback.Placeholder(i, 1) + "/" + feedback.Placeholder(i+1, 1), Additions: i + 1, Deletions: i}).Key("file" + strconv.Itoa(i))
		}
	})
}

func autoMergeMethodFor(label string) string {
	if i := slices.Index(autoMergeChoices, label); i > 0 {
		return autoMergeMethods[i]
	}
	return ""
}
