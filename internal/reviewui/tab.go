package reviewui

import (
	"errors"
	"fmt"
	"path/filepath"
	"strconv"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/dialog"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/review"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	DecideID           = "review.decide"
	ApproveWithNotesID = "review.approveWithNotes"
	CloseID            = "review.close"
	AddGlobalCommentID = "review.addGlobalComment"

	titlePrefix        = "Review: "
	planTitle          = "Plan"
	toolbarLabel       = "Review Toolbar"
	diffTypeLabel      = "Diff Type"
	approveLabel       = "Approve"
	sendLabel          = "Send Feedback"
	approveNotesLabel  = "Approve with Notes"
	closeLabel         = "Close"
	decisionsMenuLabel = "More Decisions"
	loadingLabel       = "Loading the changes"
	cannotLoadTitle    = "Cannot load the changes"
	emptyTitle         = "No changes to review"
	emptyMessage       = "You can still approve, send feedback or close the review."
	decideErrorTitle   = "Cannot send the decision"
	diffPanePercent    = 72
	annotationNoun     = "annotation"
)

var errNoSource = errors.New("This window cannot load the changes to review.")

type confirmKind int

const (
	confirmNone confirmKind = iota
	confirmClose
	confirmDiscard
	confirmSwitch
)

type pickState struct {
	pick, mode review.DiffMode
	dialog     bool
}

type contentKind int

const (
	contentReady contentKind = iota
	contentNoSource
	contentFailed
	contentLoading
	contentEmpty
)

type contentState struct {
	mode review.DiffMode
	kind contentKind
	err  string
}

type Tab struct {
	req      review.Request
	deps     Deps
	src      Source
	changes  Changes
	pr       PullRequest
	mode     *ui.Signal[review.DiffMode]
	pick     *ui.Signal[review.DiffMode]
	notes    *ui.Signal[[]note]
	nextID   int
	inline   *composerState
	panel    *composerState
	states   map[string]*editor.DiffState
	heights  map[any]float32
	measured *ui.Signal[int]
	split    *ui.Signal[float32]
	confirm  *ui.Signal[confirmKind]
	dialog   *ui.Signal[bool]
	done     *ui.Signal[bool]
	failure  *ui.Signal[string]
	result   review.Decision
	gone     bool
}

func New(req review.Request, deps Deps) *Tab {
	t := &Tab{req: req, deps: deps, mode: ui.NewSignal(req.Diff), pick: ui.NewSignal(req.Diff),
		notes: ui.NewSignalFunc[[]note](nil, nil), inline: newComposerState(), panel: newComposerState(),
		states: map[string]*editor.DiffState{}, heights: map[any]float32{}, measured: ui.NewSignal(0),
		split: ui.NewSignal[float32](diffPanePercent), confirm: ui.NewSignal(confirmNone), dialog: ui.NewSignal(false),
		done: ui.NewSignal(false), failure: ui.NewSignal("")}
	t.open(req.Diff)
	return t
}

func (t *Tab) open(mode review.DiffMode) {
	switch {
	case t.req.Kind == review.KindReview && t.req.PR != nil:
		if t.deps.PR != nil {
			t.pr = t.deps.PR(*t.req.PR, t.decorate)
			t.src = t.pr
		}
	case t.req.Kind == review.KindReview:
		if t.deps.Changes != nil {
			base := ""
			if mode == review.DiffBranch {
				base = t.req.Base
			}
			t.changes = t.deps.Changes(mode, base, t.decorate)
			t.src = t.changes
		}
	default:
		t.src = newDocument(t.req, t.deps, t.decorate)
	}
}

func (t *Tab) Title() string {
	switch {
	case t.req.PR != nil:
		return titlePrefix + t.req.PR.Display() + "#" + strconv.Itoa(t.req.PR.Number)
	case t.req.Kind == review.KindReview:
		return titlePrefix + filepath.Base(t.req.Folder)
	case t.req.Kind == review.KindPlan:
		return titlePrefix + planTitle
	}
	return titlePrefix + filepath.Base(t.req.File)
}

func (t *Tab) Close() {
	if t.src != nil {
		t.src.Close()
	}
}

func (t *Tab) Done() bool { return t.done.Get() }

func (t *Tab) Composing() bool { return t.inline.open() || t.panel.open() }

func (t *Tab) Decide() {
	switch {
	case t.done.Peek():
	case len(t.notes.Peek()) > 0:
		t.finish(review.Annotated, t.annotations())
	case t.req.CanApprove():
		t.finish(review.Approved, nil)
	}
}

func (t *Tab) ApproveWithNotes() {
	if !t.done.Peek() && t.req.Notes && t.req.CanApprove() && len(t.notes.Peek()) > 0 {
		t.finish(review.Approved, t.annotations())
	}
}

func (t *Tab) Dismiss() {
	if len(t.notes.Peek()) > 0 {
		t.ask(confirmClose)
		return
	}
	t.finish(review.Dismissed, nil)
}

func (t *Tab) Abandon() {
	if !t.done.Peek() {
		t.finish(review.Dismissed, nil)
	}
}

func (t *Tab) AddGlobalComment() {
	if !t.done.Peek() {
		t.panel.start(draft{open: true, ann: review.Annotation{Scope: review.ScopeGeneral}}, "", "")
	}
}

func (t *Tab) finish(d review.Decision, anns []review.Annotation) {
	if t.done.Peek() {
		return
	}
	res := review.Result{Decision: d, Annotations: anns}
	if t.changes != nil {
		res.Diff, res.Base = t.mode.Peek(), t.changes.Base()
	}
	if t.pr != nil {
		pr := t.pr.PR()
		res.PR = &pr
	}
	err := t.deps.Decide(res)
	switch {
	case errors.Is(err, review.ErrAgentGone):
		t.gone = true
	case err != nil:
		t.failure.Set(err.Error())
		return
	}
	t.result = d
	t.failure.Set("")
	t.inline.reset()
	t.panel.reset()
	t.done.Set(true)
}

func (t *Tab) ask(k confirmKind) {
	t.confirm.Set(k)
	t.dialog.Set(true)
}

func (t *Tab) switchMode() {
	if t.changes != nil {
		t.changes.Close()
	}
	mode := t.pick.Peek()
	t.notes.Set(nil)
	t.inline.reset()
	t.panel.reset()
	clear(t.states)
	clear(t.heights)
	t.open(mode)
	t.mode.Set(mode)
}

func (t *Tab) View() {
	c := ui.Current()
	var root ui.Element
	ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill)).TabStop(false).FocusRing(false).Ref(&root).Children(func() {
		t.toolbar()
		ui.Show(t.done, t.final, t.workArea)
	})
	ui.Watch(t.Composing, func(open, was bool) {
		if was && !open {
			c.Post(func() {
				if !c.Root().FocusWithin() {
					root.Focus()
				}
			})
		}
	})
	t.followPick()
}

func (t *Tab) workArea() {
	ui.SplitPercent(t.split, func() {
		ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(t.content)
	}, func() {
		ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(t.sidebar)
	}).Style(s.Width(s.Fill), s.Height(s.Fill))
	t.confirmDialog()
}

func (t *Tab) followPick() {
	ui.Watch(func() pickState {
		return pickState{pick: t.pick.Get(), mode: t.mode.Get(), dialog: t.dialog.Get()}
	}, func(st, _ pickState) {
		switch {
		case st.pick == st.mode || st.dialog:
		case len(t.notes.Peek()) == 0:
			t.switchMode()
		default:
			t.ask(confirmSwitch)
		}
	})
	ui.Watch(t.dialog.Get, func(open, _ bool) {
		if open {
			return
		}
		if t.confirm.Peek() == confirmSwitch {
			t.pick.Set(t.mode.Peek())
		}
		t.confirm.Set(confirmNone)
	})
}

func (t *Tab) contentState() contentState {
	st := contentState{mode: t.mode.Get()}
	if t.src == nil {
		st.kind = contentNoSource
		return st
	}
	loaded, _, err := t.src.Status()
	switch {
	case err != nil:
		st.kind, st.err = contentFailed, err.Error()
	case !loaded:
		st.kind = contentLoading
	case len(t.src.View().Entries()) == 0:
		st.kind = contentEmpty
	}
	return st
}

func (t *Tab) content() {
	ui.DynamicOn(t.contentState, func(st contentState) {
		switch st.kind {
		case contentNoSource:
			feedback.Error(cannotLoadTitle, errNoSource, nil)
		case contentFailed:
			feedback.Error(cannotLoadTitle, errors.New(st.err), t.src.Reload)
		case contentLoading:
			feedback.LoadingPane(loadingLabel)
		case contentEmpty:
			feedback.Empty(feedback.EmptyOptions{Icon: icons.Check, Title: emptyTitle, Message: emptyMessage})
		default:
			t.src.View().Render(t.src.Options())
		}
	})
}

func (t *Tab) toolbar() {
	p := token.Of()
	ui.Row().Style(s.Width(s.Fill), s.MinHeight(token.ToolbarHeight.Px()), s.NoShrink(true), s.Padding(token.GapInline.Px(), token.PadRow.Px()), s.Gap(token.GapControl.Px()), s.Align(s.Center), s.BorderColor(p.Border.Default), s.BorderWidth(0, 0, token.BorderWidth.Px(), 0)).
		Role(ui.RoleToolbar).Label(toolbarLabel).FocusGroup(ui.Horizontal).Children(func() {
		ui.Icon(icons.Comment).Style(s.Width(token.IconSize.Px()), s.Height(token.IconSize.Px()), s.TextColor(p.Icon), s.NoShrink(true)).AccessHidden(true)
		design.Text(t.subject, token.TextStrong).Style(s.SingleLine(true), s.Shrink(1), s.MinWidth(0))
		ui.Show(t.choosesDiff, func() {
			action.Select(diffTypeLabel, t.pick, diffOptions(), action.SelectOptions{ID: "diff-type"})
		})
		design.Spacer()
		ui.Show(t.failed, func() {
			design.Text(t.failureText, token.TextLabel).Style(s.SingleLine(true), s.Shrink(1), s.MinWidth(0), s.TextColor(p.Severity.Error))
		})
		ui.Show(t.undecided, func() {
			close, _ := action.Lookup(CloseID)
			action.Button(closeLabel, action.ButtonOptions{Keys: close.Keys, ID: CloseID}).OnClick(t.Dismiss)
			t.decision()
		})
	})
}

func (t *Tab) choosesDiff() bool { return t.changes != nil && !t.done.Get() }

func (t *Tab) failed() bool { return t.failure.Get() != "" }

func (t *Tab) failureText() string { return decideErrorTitle + ": " + t.failure.Get() }

func (t *Tab) undecided() bool { return !t.done.Get() }

func (t *Tab) subject() string {
	switch {
	case t.req.PR != nil:
		if t.pr != nil {
			if pr := t.pr.PR(); pr.Title != "" {
				return fmt.Sprintf("%s#%d %s", pr.Repo, pr.Number, pr.Title)
			}
		}
		return t.req.PR.Display() + "#" + strconv.Itoa(t.req.PR.Number)
	case t.req.Kind == review.KindReview:
		base := ""
		if t.changes != nil {
			base = t.changes.Base()
		}
		return review.DescribeDiff(t.mode.Get(), base)
	case t.req.Kind == review.KindPlan:
		return planTitle
	}
	return documentName(t.req)
}

func diffOptions() []action.Option[review.DiffMode] {
	out := make([]action.Option[review.DiffMode], len(review.DiffModes))
	for i, m := range review.DiffModes {
		out[i] = action.Option[review.DiffMode]{Value: m, Label: m.Title()}
	}
	return out
}

func (t *Tab) decision() {
	decide, _ := action.Lookup(DecideID)
	if !t.req.CanApprove() {
		action.Button(sendLabel, action.ButtonOptions{Variant: action.Primary, Keys: decide.Keys, Disabled: t.unannotated, ID: DecideID}).OnClick(t.Decide)
		return
	}
	ui.DynamicOn(t.annotated, func(has bool) {
		if !has {
			action.Button(approveLabel, action.ButtonOptions{Variant: action.Primary, Keys: decide.Keys, ID: DecideID}).OnClick(t.Decide)
			return
		}
		action.SplitButton(sendLabel, action.SplitOptions{Variant: action.Primary, Keys: decide.Keys, ID: DecideID, MenuLabel: decisionsMenuLabel, Menu: t.decisionsMenu}).OnClick(t.Decide)
	})
}

func (t *Tab) annotated() bool { return len(t.notes.Get()) > 0 }

func (t *Tab) unannotated() bool { return !t.annotated() }

func (t *Tab) decisionsMenu(m *ui.Menu) {
	if t.req.Notes {
		notes, _ := action.Lookup(ApproveWithNotesID)
		action.Item(m, approveNotesLabel, action.ItemOptions{Detail: notes.Keys, ID: ApproveWithNotesID}).OnClick(t.ApproveWithNotes)
	}
	action.Item(m, discardLabel(len(t.notes.Peek())), action.ItemOptions{ID: "approve-discard"}).OnClick(func() { t.ask(confirmDiscard) })
}

func discardLabel(n int) string {
	return "Approve, Discard " + countOf(n, "Annotation")
}

func countOf(n int, noun string) string {
	if n == 1 {
		return "1 " + noun
	}
	return fmt.Sprintf("%d %ss", n, noun)
}

func (t *Tab) confirmDialog() {
	ui.DynamicOn(t.confirm.Get, func(kind confirmKind) {
		if kind == confirmNone {
			return
		}
		n := len(t.notes.Peek())
		var title, hint, ok string
		var run func()
		switch kind {
		case confirmClose:
			title, hint, ok = "Annotations Won't Be Sent", fmt.Sprintf("Closing the review discards %s. The agent gets no feedback.", countOf(n, annotationNoun)), "Close Review"
			run = func() { t.finish(review.Dismissed, nil) }
		case confirmDiscard:
			title, hint, ok = "Approve and Discard Annotations?", fmt.Sprintf("The agent gets an approval without your %s.", countOf(n, annotationNoun)), approveLabel
			run = func() { t.finish(review.Approved, nil) }
		case confirmSwitch:
			title, hint, ok = "Switch the Diff?", fmt.Sprintf("Switching to %s discards %s.", t.pick.Peek().Title(), countOf(n, annotationNoun)), "Switch"
			run = t.switchMode
		}
		dialog.Modal(t.dialog, title, dialog.Options{Hint: hint}, func() {
			dialog.Actions(func() {
				action.Button(cancelLabel, action.ButtonOptions{ID: "confirm-cancel"}).OnClick(func() { t.dialog.Set(false) })
				action.Button(ok, action.ButtonOptions{Variant: action.Primary, ID: "confirm-ok"}).OnClick(func() {
					run()
					t.dialog.Set(false)
				})
			})
		})
	})
}

func (t *Tab) final() {
	o := feedback.EmptyOptions{Icon: icons.Check}
	switch t.result {
	case review.Annotated:
		o.Title, o.Message = "Feedback Sent", "The agent received your feedback."
	case review.Approved:
		o.Title, o.Message = "Changes Approved", "The agent received your approval."
	default:
		o.Icon, o.Title, o.Message = icons.Close, "Review Closed", "The agent was told that the review closed without feedback."
	}
	if t.gone {
		o.Icon, o.Message = icons.Warning, "The agent stopped waiting, so it did not receive this decision."
	}
	o.Message += " You can close this tab."
	ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() { feedback.Empty(o) })
}
