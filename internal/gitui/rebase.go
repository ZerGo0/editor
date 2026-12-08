package gitui

import (
	"context"
	"slices"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	rewordMinLines = 2
	rewordMaxLines = 6
)

func displayRev(rev string) string {
	if isHashLike(rev) {
		return shortHash(rev)
	}
	return rev
}

type rebaseState struct {
	listState[git.TodoItem]
	onto     *ui.Signal[string]
	choices  map[string]*ui.Signal[string]
	messages map[string]*ui.Signal[string]
}

type rebaseKind int

const (
	rebaseFailed rebaseKind = iota
	rebaseLoading
	rebaseEmpty
	rebaseShown
)

func newRebaseState() rebaseState {
	return rebaseState{
		listState: newListState[git.TodoItem](false),
		onto:      ui.NewSignal(""),
		choices:   map[string]*ui.Signal[string]{},
		messages:  map[string]*ui.Signal[string]{},
	}
}

func (s *rebaseState) kind() rebaseKind {
	switch {
	case s.err.Get() != nil:
		return rebaseFailed
	case s.loading.Get():
		return rebaseLoading
	case len(s.items.Get()) == 0:
		return rebaseEmpty
	}
	return rebaseShown
}

func (s *rebaseState) actions() []string {
	items := s.items.Get()
	actions := make([]string, len(items))
	for i, it := range items {
		actions[i] = s.choices[it.OID].Get()
	}
	return actions
}

func (s *rebaseState) problem() error {
	_, err := buildTodo(s.items.Get(), s.actions())
	return err
}

func (s *rebaseState) subject(it git.TodoItem) string {
	if msg := s.messages[it.OID].Get(); msg != "" && s.choices[it.OID].Get() == string(git.ActionReword) {
		return git.FirstLine(msg)
	}
	return it.Subject
}

func (s *rebaseState) move(step int) {
	items := slices.Clone(s.items.Peek())
	j := moveTodo(items, s.actions(), s.selected.Peek(), step)
	s.items.Set(items)
	s.selected.Set(j)
}

func (g *Git) startRebase() {
	if !g.ready() {
		return
	}
	if st := g.status(); st != nil && st.Upstream != "" {
		g.openRebase(st.Upstream)
		return
	}
	g.openBranchPicker("Rebase onto", g.openRebase)
}

func (g *Git) openRebase(onto string) {
	if !g.ready() {
		return
	}
	s := &g.rebase
	s.onto.Set(onto)
	s.reopen()
	g.loadTodo()
}

func (g *Git) loadTodo() {
	s := &g.rebase
	gen, r, onto := s.begin(), g.repo, s.onto.Peek()
	applog.Go(func() {
		items, err := r.RebaseTodo(g.ctx, onto)
		g.post(func() {
			if gen != s.gen {
				return
			}
			s.choices, s.messages = map[string]*ui.Signal[string]{}, map[string]*ui.Signal[string]{}
			for _, it := range items {
				s.choices[it.OID] = ui.NewSignal(string(it.Action))
				s.messages[it.OID] = ui.NewSignal("")
			}
			s.apply(gen, items, err)
			if len(items) > 0 {
				s.selected.Set(0)
			}
		})
	})
}

func (g *Git) rebaseDialog() {
	s := &g.rebase
	g.closeWhenUnavailable(s.open)
	ui.DynamicOn(s.onto.Get, func(onto string) {
		modal(s.open, "Rebase Commits onto "+displayRev(onto), token.DialogWidthWide, func() {
			ui.DynamicOn(s.kind, func(k rebaseKind) {
				switch k {
				case rebaseFailed:
					errorState("Cannot list the commits to rebase", s.err.Peek(), g.loadTodo)
				case rebaseLoading:
					todoSkeleton("Loading commits")
				case rebaseEmpty:
					emptyState("No commits to rebase", "The current branch has no commits after "+displayRev(onto)+".")
					dialogButtons(func() { s.open.Set(false) }, "Start Rebasing", func() bool { return true }, func() {})
				default:
					g.todoList()
					g.rewordEditor()
					ui.Show(func() bool { return s.problem() != nil }, func() {
						errorText(func() string {
							if err := s.problem(); err != nil {
								return err.Error()
							}
							return ""
						})
					})
					dialogButtons(func() { s.open.Set(false) }, "Start Rebasing", func() bool { return s.problem() != nil || g.isBusy() }, g.runRebase)
				}
			})
		})
	})
}

func (g *Git) todoList() {
	s := &g.rebase
	ui.Row().Style(style.Width(style.Fill), style.Gap(token.GapTight.Px()), style.Align(style.Center)).Children(func() {
		secondary("Commits are applied from top to bottom.").Style(style.Grow(1))
		iconButton("Move Up", icons.ChevronUp, func() bool { return s.selected.Get() <= 0 }, func() { s.move(-1) })
		iconButton("Move Down", icons.ChevronDown, func() bool { return s.selected.Get() < 0 || s.selected.Get() >= len(s.items.Get())-1 }, func() { s.move(1) })
	})
	options := todoOptions()
	p := token.Of()
	var l *ui.ListElement[listRow[git.TodoItem], int]
	focused := func() bool { return l.FocusWithin() }
	boxFrame(func() {
		l = ui.List(s.rows, listRowKey[git.TodoItem], func(r listRow[git.TodoItem], row ui.ListRow) {
			idle := style.Hover(style.Background(p.List.Hover))
			active := style.Background(p.List.ActiveSelection)
			chosen := style.Background(p.List.InactiveSelection)
			todoRow().Style(style.Dynamic(func() style.Attr {
				switch {
				case row.Selected() && focused():
					return active
				case row.Selected():
					return chosen
				}
				return idle
			})).Children(func() {
				todoRowContent(r.Item.OID, func() string { return s.subject(r.Item) }, s.choices[r.Item.OID], options)
			})
		})
		l.Select(s.selected).RowLabel(func(r listRow[git.TodoItem]) string { return r.Item.Subject })
		l.Style(style.Width(style.Fill), style.Height(style.Fill), style.Background(style.Transparent)).Label("Rebase Commits")
		l.OnShortcut(ui.Alt, ui.KeyUp, func() { s.move(-1) })
		l.OnShortcut(ui.Alt, ui.KeyDown, func() { s.move(1) })
	})
}

type rewordKey struct {
	oid    string
	reword bool
}

func (s *rebaseState) rewordKey() rewordKey {
	items, i := s.items.Get(), s.selected.Get()
	if i < 0 || i >= len(items) {
		return rewordKey{}
	}
	oid := items[i].OID
	return rewordKey{oid: oid, reword: s.choices[oid].Get() == string(git.ActionReword)}
}

func (g *Git) rewordEditor() {
	s := &g.rebase
	ui.DynamicOn(s.rewordKey, func(k rewordKey) {
		if !k.reword {
			return
		}
		var it git.TodoItem
		for _, candidate := range s.items.Peek() {
			if candidate.OID == k.oid {
				it = candidate
			}
		}
		msg := s.messages[k.oid]
		ui.Watch(func() int { return len(s.items.Get()) }, func(int, int) {
			if msg.Peek() == "" {
				msg.Set(it.Subject)
			}
		})
		secondary("New message for " + shortHash(it.OID))
		field.TextArea("New Commit Message", msg, field.AreaOptions{MinLines: rewordMinLines, MaxLines: rewordMaxLines, ID: "reword-" + it.OID})
	})
}

func (g *Git) runRebase() {
	s := &g.rebase
	items, err := buildTodo(s.items.Peek(), s.actions())
	if err != nil {
		return
	}
	messages := map[string]string{}
	for _, it := range items {
		if msg := strings.TrimSpace(s.messages[it.OID].Peek()); it.Action == git.ActionReword && msg != "" {
			messages[it.OID] = msg
		}
	}
	onto := s.onto.Peek()
	s.open.Set(false)
	g.do(op{
		title:  "Rebase",
		banner: true,
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			return r.RebaseInteractive(ctx, onto, items, messages)
		},
		done: func(res git.OpResult) {
			if !res.Stopped {
				g.h.Notify("Rebased " + g.headLabel())
			}
			g.headChanged()
		},
	})
}

func todoOptions() []action.Option[string] {
	options := make([]action.Option[string], len(todoActions))
	for i, a := range todoActions {
		options[i] = action.Option[string]{Value: a, Label: a}
	}
	return options
}

func todoRow() ui.Element {
	return ui.Row().Style(style.Width(style.Fill), style.Padding(token.Space2.Px(), token.PadRow.Px()), style.Gap(token.GapControl.Px()), style.Align(style.Center))
}

func todoRowContent(oid string, subject func() string, choice *ui.Signal[string], options []action.Option[string]) {
	p := token.Of()
	ui.Row().Style(style.Width(token.ColumnMedium.Px()), style.NoShrink(true)).Children(func() {
		action.Select("Action for "+shortHash(oid), choice, options, action.SelectOptions{ID: "action"})
	})
	dropped := style.Of(style.Strikethrough(true), style.TextColor(p.Text.Muted))
	kept := style.TextColor(p.Text.Primary)
	token.TextBody.Apply(ui.Text(subject)).Style(style.SingleLine(true), style.Grow(1), style.Shrink(1), style.MinWidth(0), style.Dynamic(func() style.Attr {
		if choice.Get() == string(git.ActionDrop) {
			return dropped
		}
		return kept
	}))
	secondary(shortHash(oid)).Style(style.SingleLine(true), style.NoShrink(true))
}
