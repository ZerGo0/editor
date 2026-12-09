package prui

import (
	"context"
	"errors"
	"fmt"
	"slices"
	"strconv"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/action"
	modal "github.com/ZerGo0/editor/internal/design/dialog"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const dialogTextLines = 6

var errCancelled = errors.New("prui: cancelled")

var reviewChoices = []string{"Comment", "Approve", "Request Changes"}

var reviewEvents = []string{github.ReviewComment, github.ReviewApprove, github.ReviewRequestChanges}

type dialogInput struct {
	body    string
	subject string
	choice  int
	checks  []bool
}

type dialogCheck struct {
	label string
	on    bool
}

type dialog struct {
	title        string
	hint         string
	placeholder  string
	action       string
	subjectLabel string
	subject      string
	body         string
	noBody       bool
	choices      []string
	choice       int
	checks       []dialogCheck
	suggest      string
	validate     func(in dialogInput) string
	submit       func(ctx context.Context, in dialogInput) (func(), error)
}

type dialogState struct {
	spec    dialog
	open    *ui.Signal[bool]
	subject *ui.Signal[string]
	body    *ui.Signal[string]
	choice  *ui.Signal[int]
	checks  []*ui.Signal[bool]
	busy    *ui.Signal[bool]
	err     *ui.Signal[string]
}

func trimmed(s string) string {
	return strings.TrimSpace(s)
}

func requireBody(message string) func(in dialogInput) string {
	return func(in dialogInput) string {
		if in.body == "" {
			return message
		}
		return ""
	}
}

func (p *PRs) openDialog(dl dialog) {
	st := &dialogState{
		spec:    dl,
		open:    ui.NewSignal(true),
		subject: ui.NewSignal(dl.subject),
		body:    ui.NewSignal(dl.body),
		choice:  ui.NewSignal(dl.choice),
		busy:    ui.NewSignal(false),
		err:     ui.NewSignal(""),
	}
	for _, c := range dl.checks {
		st.checks = append(st.checks, ui.NewSignal(c.on))
	}
	p.dialog.Set(st)
}

func (p *PRs) openReviewDialog(d *prData, choice int) {
	be, repo, number, pending := p.be, p.repo, d.number, d.pendingReview
	hint := "Your review is sent with the comments you added in the diffs."
	if pending == "" {
		hint = "Review the changes and send your verdict."
	}
	p.openDialog(dialog{
		title:       fmt.Sprintf("Submit Review for #%d", number),
		hint:        hint,
		placeholder: "Review summary",
		action:      "Submit Review",
		choices:     reviewChoices,
		choice:      choice,
		validate: func(in dialogInput) string {
			event := reviewEvents[in.choice]
			if in.body == "" && (event == github.ReviewRequestChanges || event == github.ReviewComment && pending == "") {
				return "Write a summary for this review."
			}
			return ""
		},
		submit: func(ctx context.Context, in dialogInput) (func(), error) {
			id := pending
			if id == "" {
				var err error
				if id, err = be.StartReview(ctx, repo, number); err != nil {
					return nil, err
				}
			}
			if err := be.SubmitReview(ctx, id, reviewEvents[in.choice], in.body); err != nil {
				return nil, err
			}
			return func() {
				d.pendingReview = ""
				d.touch()
				p.Host.Notify(fmt.Sprintf("Submitted review for #%d", number))
				p.loadDetail(d)
			}, nil
		},
	})
}

func (p *PRs) submitDialog() {
	st := p.dialog.Peek()
	if st == nil || st.busy.Peek() {
		return
	}
	dl := st.spec
	in := dialogInput{body: trimmed(st.body.Peek()), subject: trimmed(st.subject.Peek()), choice: st.choice.Peek()}
	for _, c := range st.checks {
		in.checks = append(in.checks, c.Peek())
	}
	if dl.validate != nil {
		if msg := dl.validate(in); msg != "" {
			st.err.Set(msg)
			return
		}
	}
	st.busy.Set(true)
	st.err.Set("")
	applog.Go(func() {
		apply, err := dl.submit(p.Ctx, in)
		p.Post(func() {
			current := st == p.dialog.Peek()
			if current {
				st.busy.Set(false)
			}
			switch {
			case errors.Is(err, errCancelled):
			case err != nil && current:
				p.AuthFailure(err)
				st.err.Set(ghshared.ErrorText(err))
			case err != nil:
				p.Host.ShowError(dl.title, err)
			default:
				if current {
					st.open.Set(false)
				}
				if apply != nil {
					apply()
				}
			}
		})
	})
}

type pickerState struct {
	title    string
	action   string
	single   bool
	apply    func(ctx context.Context, selected []string) (func(), error)
	open     *ui.Signal[bool]
	items    *ui.Signal[[]string]
	selected *ui.Set[string]
	filter   *ui.Signal[string]
	loading  *ui.Signal[bool]
	busy     *ui.Signal[bool]
	err      *ui.Signal[string]
}

func (p *PRs) openPicker(title, action string, single bool, selected []string, load func(ctx context.Context) ([]string, error), apply func(ctx context.Context, selected []string) (func(), error)) {
	pk := &pickerState{
		title:    title,
		action:   action,
		single:   single,
		apply:    apply,
		open:     ui.NewSignal(true),
		items:    ui.NewSignalFunc[[]string](nil, nil),
		selected: ui.NewSet(selected...),
		filter:   ui.NewSignal(""),
		loading:  ui.NewSignal(true),
		busy:     ui.NewSignal(false),
		err:      ui.NewSignal(""),
	}
	p.picker.Set(pk)
	applog.Go(func() {
		items, err := load(p.Ctx)
		p.Post(func() {
			if pk != p.picker.Peek() {
				return
			}
			pk.loading.Set(false)
			if err != nil {
				p.AuthFailure(err)
				pk.err.Set(ghshared.ErrorText(err))
				return
			}
			for _, s := range pk.selected.PeekKeys() {
				if !slices.Contains(items, s) {
					items = append(items, s)
				}
			}
			slices.Sort(items)
			pk.items.Set(items)
		})
	})
}

func (pk *pickerState) chosen() []string {
	out := slices.Clone(pk.selected.PeekKeys())
	slices.Sort(out)
	return out
}

func (pk *pickerState) visible() []string {
	needle := strings.ToLower(trimmed(pk.filter.Get()))
	var out []string
	for _, s := range pk.items.Get() {
		if needle == "" || strings.Contains(strings.ToLower(s), needle) {
			out = append(out, s)
		}
	}
	return out
}

func (p *PRs) submitPicker() {
	pk := p.picker.Peek()
	if pk == nil || pk.busy.Peek() || pk.loading.Peek() {
		return
	}
	pk.busy.Set(true)
	pk.err.Set("")
	selected := pk.chosen()
	applog.Go(func() {
		done, err := pk.apply(p.Ctx, selected)
		p.Post(func() {
			current := pk == p.picker.Peek()
			if current {
				pk.busy.Set(false)
			}
			switch {
			case err != nil && current:
				p.AuthFailure(err)
				pk.err.Set(ghshared.ErrorText(err))
			case err != nil:
				p.Host.ShowError("Cannot update pull request", err)
			default:
				if current {
					pk.open.Set(false)
				}
				if done != nil {
					done()
				}
			}
		})
	})
}

func (p *PRs) Overlay() {
	ui.Show(func() bool { return !p.Closed() }, func() {
		ui.DynamicOn(p.dialog.Get, func(st *dialogState) {
			if st != nil {
				p.dialogView(st)
			}
		})
		ui.DynamicOn(p.picker.Get, func(pk *pickerState) {
			if pk != nil {
				p.pickerView(pk)
			}
		})
	})
}

func keepOpenWhileBusy(open *ui.Signal[bool], busy *ui.Signal[bool]) {
	ui.Watch(open.Get, func(isOpen, _ bool) {
		if !isOpen && busy.Peek() {
			open.Set(true)
		}
	})
}

func workingSpinner(busy *ui.Signal[bool]) {
	ui.Show(busy, func() { feedback.Spinner("Working") })
}

func errorNotice(err *ui.Signal[string]) {
	ui.DynamicOn(err.Get, func(msg string) {
		if msg != "" {
			feedback.Notice(feedback.NoticeOptions{Tone: token.ToneError, Text: msg})
		}
	})
}

func (p *PRs) dialogView(st *dialogState) {
	dl := st.spec
	keepOpenWhileBusy(st.open, st.busy)
	modal.Modal(st.open, dl.title, modal.Options{Hint: dl.hint}, func() {
		if len(dl.choices) > 0 {
			action.Segmented("Choice", st.choice, dl.choices, action.SegmentedOptions{})
		}
		if dl.subjectLabel != "" {
			field.TextInput(dl.subjectLabel, st.subject, field.InputOptions{Placeholder: dl.subjectLabel})
		}
		if !dl.noBody {
			field.TextArea(dl.title, st.body, field.AreaOptions{Placeholder: dl.placeholder, MinLines: dialogTextLines, AutoFocus: true, ID: "dialog-body"})
		}
		if dl.suggest != "" {
			ghshared.SmallButton("Insert Suggestion", nil).OnClick(func() { st.body.Set(appendSuggestion(st.body.Peek(), dl.suggest)) })
		}
		for i, c := range dl.checks {
			action.Checkbox(c.label, st.checks[i], action.ChoiceOptions{ID: "check-" + strconv.Itoa(i)})
		}
		errorNotice(st.err)
		modal.Actions(func() {
			workingSpinner(st.busy)
			action.Button("Cancel", action.ButtonOptions{}).OnClick(func() { st.open.Set(false) })
			action.Button(dl.action, action.ButtonOptions{Variant: action.Primary, Disabled: st.busy.Get}).OnClick(p.submitDialog)
		})
	})
}

const pickWords = 2

var pickRowShape = style.Of(style.Height(token.RowHeight.Px()))

var pickListShape = style.Of(style.Height(token.ListHeightMax.Px()), style.Width(style.Fill))

func pickRow(item string, on *ui.Signal[bool]) ui.Element {
	return action.Checkbox(item, on, action.ChoiceOptions{ID: "pick-" + item}).Style(pickRowShape)
}

type pickKind int

const (
	pickLoading pickKind = iota
	pickFailed
	pickItems
)

func (p *PRs) pickerView(pk *pickerState) {
	keepOpenWhileBusy(pk.open, pk.busy)
	modal.Modal(pk.open, pk.title, modal.Options{}, func() {
		field.SearchInput("Filter", pk.filter, field.SearchOptions{Placeholder: "Filter", ID: "filter"})
		ui.DynamicOn(func() pickKind {
			switch {
			case pk.loading.Get():
				return pickLoading
			case pk.err.Get() != "" && len(pk.items.Get()) == 0:
				return pickFailed
			}
			return pickItems
		}, func(k pickKind) {
			switch k {
			case pickLoading:
				feedback.Skeleton("Loading", func() {
					for i := range list.SkeletonRows {
						pickRow(feedback.Placeholder(i, pickWords), ui.NewSignal(false)).Key(i)
					}
				})
			case pickFailed:
				errorNotice(pk.err)
			default:
				pickList(pk)
				ui.DynamicOn(func() bool { return pk.err.Get() != "" }, func(failed bool) {
					if failed {
						errorNotice(pk.err)
					}
				})
			}
		})
		modal.Actions(func() {
			workingSpinner(pk.busy)
			action.Button("Cancel", action.ButtonOptions{}).OnClick(func() { pk.open.Set(false) })
			action.Button(pk.action, action.ButtonOptions{Variant: action.Primary, Disabled: func() bool { return pk.busy.Get() || pk.loading.Get() }}).OnClick(p.submitPicker)
		})
	})
}

func pickList(pk *pickerState) {
	ui.DynamicOn(func() bool { return len(pk.visible()) == 0 }, func(none bool) {
		if none {
			ghshared.MutedText("Nothing matches.")
		}
	})
	ui.ScrollView().Style(pickListShape).Children(func() {
		ui.For(pk.visible, func(item string) string { return item }, func(item string) {
			on := ui.NewSignal(pk.selected.PeekHas(item))
			ui.Watch(func() bool { return pk.selected.Has(item) }, func(v, _ bool) { on.Set(v) })
			pickRow(item, on).OnChange(func() {
				if pk.single {
					pk.selected.Clear()
				}
				pk.selected.Set(item, on.Peek())
			})
		})
	})
}

func appendSuggestion(body, code string) string {
	block := "```suggestion\n" + code + "\n```"
	if strings.TrimSpace(body) == "" {
		return block
	}
	return strings.TrimRight(body, "\n") + "\n\n" + block
}
