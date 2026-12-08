package issueui

import (
	"context"
	"fmt"
	"slices"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/github"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	createViewID      = "issue/new"
	createViewTitle   = "Create Issue"
	createBodyLines   = 8
	noMilestoneOption = "No milestone"
	fenceChar         = "`"
	minFenceLength    = 3
	maxSnippetLines   = 60
)

type createDraft struct {
	title string
	body  string
}

type createForm struct {
	title     *ui.Signal[string]
	body      *ui.Signal[string]
	labels    *ui.Signal[[]string]
	assignees *ui.Signal[[]string]
	milestone *ui.Signal[string]
	busy      *ui.Signal[string]
	err       string
}

func newCreateForm(draft createDraft) *createForm {
	return &createForm{
		title:     ui.NewSignal(draft.title),
		body:      ui.NewSignal(draft.body),
		labels:    ui.NewSignalFunc[[]string](nil, slices.Equal),
		assignees: ui.NewSignalFunc[[]string](nil, slices.Equal),
		milestone: ui.NewSignal(noMilestoneOption),
		busy:      ui.NewSignal(""),
	}
}

func (i *Issues) openCreate(draft createDraft) {
	if !i.requireReady() {
		return
	}
	if i.create.Peek() == nil || draft != (createDraft{}) {
		i.create.Set(newCreateForm(draft))
	}
	i.ensureMeta()
	i.Host.OpenView(createViewID, createViewTitle, i.createView)
}

func (f *createForm) blocked() string {
	if trimmed(f.title.Get()) == "" {
		return "Enter a title."
	}
	return ""
}

func (i *Issues) submitCreate(f *createForm) {
	if f.blocked() != "" {
		return
	}
	in := github.IssueInput{
		Title:     trimmed(f.title.Peek()),
		Body:      f.body.Peek(),
		Labels:    f.labels.Peek(),
		Assignees: f.assignees.Peek(),
		Milestone: i.meta.Peek().milestoneNumber(f.milestone.Peek()),
	}
	be, repo := i.be, i.repo
	f.err = ""
	i.Act(f.busy, "Creating issue", "Cannot create the issue", func(ctx context.Context) (func(), error) {
		issue, err := be.CreateIssue(ctx, repo, in)
		if err != nil {
			return nil, err
		}
		return func() {
			if i.create.Peek() == f {
				i.create.Set(nil)
			}
			i.Host.CloseView(createViewID)
			i.markListsStale()
			i.Host.Notify(fmt.Sprintf("Created #%d", issue.Number))
			i.openIssue(issue.Number, &issue)
		}, nil
	})
}

type createKey struct {
	closed bool
	ready  bool
	form   *createForm
}

func (i *Issues) createView() {
	ui.DynamicOn(func() createKey { return createKey{closed: i.Closed(), ready: i.ready(), form: i.create.Get()} }, func(k createKey) {
		if k.closed {
			return
		}
		detail.Page(func() {
			detail.Body(createViewTitle, token.FormMaxWidth, func() {
				design.Text(createViewTitle, token.TextHeading)
				switch {
				case k.form == nil:
					ghshared.MutedText("Use Create Issue in the Issues view to start a new issue.")
				case !k.ready:
					ghshared.StateView(func() ghshared.StateMessage { return i.StateMessage(i.repo.Host) }, i.Connect)
				default:
					i.createFields(k.form)
				}
			})
		})
	})
}

func (i *Issues) createFields(f *createForm) {
	detail.Field("Title", func() {
		field.TextInput("Title", f.title, field.InputOptions{Placeholder: "Issue title", AutoFocus: true, ID: "title"})
	})
	detail.Field("Description", func() {
		field.TextArea("Description", f.body, field.AreaOptions{Placeholder: "Describe the issue (Markdown is supported)", MinLines: createBodyLines, ID: "body"})
	})
	ui.Show(func() bool { return i.meta.Get().loading }, func() {
		ui.Row().Style(s.Width(s.Fill), s.Align(s.Center), s.Gap(token.GapControl.Px())).Children(func() {
			feedback.Spinner("Loading labels, people and milestones")
			ghshared.MutedText("Loading labels, people and milestones...")
		})
	})
	ui.DynamicOn(func() error { return i.meta.Get().err }, func(err error) {
		if err != nil {
			ghshared.ErrorNotice(fmt.Errorf("Some choices could not be loaded: %s", ghshared.ErrorText(err)), i.loadMeta)
		}
	})
	detail.Field("Labels", func() {
		ui.TokenField(f.labels, func() []string { return i.meta.Get().labelNames() }).Placeholder("Add a label").Label("Labels")
	})
	detail.Field("Assignees", func() {
		ui.TokenField(f.assignees, func() []string { return i.meta.Get().userLogins() }).Placeholder("Add a person").Label("Assignees")
	})
	detail.Field("Milestone", func() {
		action.Select("Milestone", f.milestone, func() []action.Option[string] { return ghshared.Options(i.meta.Get().milestoneOptions()) }, action.SelectOptions{ID: "milestone"})
	})
	if f.err != "" {
		feedback.Notice(feedback.NoticeOptions{Tone: token.ToneError, Text: f.err})
	}
	ui.Row().Style(s.Width(s.Fill), s.Align(s.Center), s.Justify(s.End), s.Gap(token.GapControl.Px())).Children(func() {
		ghshared.CreateFooter(f.busy.Get, f.blocked).Label("Create issue").OnClick(func() { i.submitCreate(f) })
	})
}

func codeFence(text string) string {
	longest, run := 0, 0
	for _, r := range text {
		if string(r) == fenceChar {
			run++
			longest = max(longest, run)
			continue
		}
		run = 0
	}
	return strings.Repeat(fenceChar, max(minFenceLength, longest+1))
}

func fencedSnippet(text string) string {
	lines := strings.Split(strings.TrimRight(text, "\r\n"), "\n")
	if len(lines) > maxSnippetLines {
		lines = append(lines[:maxSnippetLines], "...")
	}
	body := strings.Join(lines, "\n")
	fence := codeFence(body)
	return fence + "\n" + body + "\n" + fence
}

func locationBody(rel string, line int, snippet string) string {
	body := fmt.Sprintf("Found in `%s:%d`.", rel, line+1)
	if strings.TrimSpace(snippet) != "" {
		body += "\n\n" + fencedSnippet(snippet)
	}
	return body
}

func (i *Issues) createAt(title, path string, startLine, endLine int, snippet string) {
	if !i.requireReady() {
		return
	}
	root := i.Host.RootDir()
	applog.Go(func() {
		link, err := i.Permalink(path, startLine, endLine)
		rel := path
		if r, relErr := repoRelative(root, path); relErr == nil {
			rel = r
		}
		i.Post(func() {
			body := link
			if err != nil {
				i.Host.ShowError(permalinkErrorTitle, err)
				body = locationBody(rel, startLine, snippet)
			}
			i.openCreate(createDraft{title: title, body: body})
		})
	})
}

func (i *Issues) CreateFromTODO(path string, line int, text string) {
	i.createAt(trimmed(text), path, line, line, "")
}

func (i *Issues) CreateFromSelection(path string, startLine, endLine int, selected string) {
	i.createAt("", path, startLine, endLine, selected)
}
