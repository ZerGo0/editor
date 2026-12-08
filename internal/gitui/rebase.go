package gitui

import (
	"context"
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

// TODO(mygo 1.0): ui.ListState is gone: List takes items, a key and a row function; selection is a *ui.Signal[K] or a *ui.Set[K]
type rebaseState struct {
	open     bool
	onto     string
	loading  bool
	err      error
	gen      int
	items    []git.TodoItem
	actions  []string
	messages map[string]string
	list     ui.ListState
	selected int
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
	g.rebase = rebaseState{open: true, onto: onto, selected: -1, messages: map[string]string{}}
	g.loadTodo()
}

func (g *Git) loadTodo() {
	s := &g.rebase
	s.gen++
	gen, r, onto := s.gen, g.repo, s.onto
	s.loading, s.err = true, nil
	applog.Go(func() {
		items, err := r.RebaseTodo(g.ctx, onto)
		g.post(func() {
			if gen != s.gen {
				return
			}
			s.loading, s.err, s.items = false, err, items
			s.actions = make([]string, len(items))
			for i, it := range items {
				s.actions[i] = string(it.Action)
			}
			if len(items) > 0 {
				s.selected = 0
			}
		})
	})
}

func (g *Git) rebaseDialog() {
	s := &g.rebase
	if s.open && !g.ready() {
		s.open = false
	}
	modal(&s.open, "Rebase Commits onto "+displayRev(s.onto), token.DialogWidthWide, func() {
		switch {
		case s.err != nil:
			errorState("Cannot list the commits to rebase", s.err, g.loadTodo)
			return
		case s.loading:
			todoSkeleton("Loading commits")
			return
		case len(s.items) == 0:
			emptyState("No commits to rebase", "The current branch has no commits after "+displayRev(s.onto)+".")
			dialogButtons(func() { s.open = false }, "Start Rebasing", true, func() {})
			return
		}
		g.todoList()
		g.rewordEditor()
		_, problem := buildTodo(s.items, s.actions)
		if problem != nil {
			errorText(problem.Error())
		}
		dialogButtons(func() { s.open = false }, "Start Rebasing", problem != nil || g.busy.Get() != "", g.runRebase)
	})
}

func (g *Git) todoList() {
	s := &g.rebase
	items := s.items
	// TODO(mygo 1.0): .Gap(token.GapTight.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	ui.Row().Style(style.Width(style.Fill), style.Gap(token.GapTight.Px()), style.Align(style.Center)).Children(func() {
		secondary("Commits are applied from top to bottom.").Style(style.Grow(1))
		if iconButton("Move Up", icons.ChevronUp, s.selected <= 0) {
			s.selected = moveTodo(s.items, s.actions, s.selected, -1)
		}
		if iconButton("Move Down", icons.ChevronDown, s.selected < 0 || s.selected >= len(items)-1) {
			s.selected = moveTodo(s.items, s.actions, s.selected, 1)
		}
	})
	s.list.Key = func(i int) any { return items[i].OID }
	s.list.Label = func(i int) string { return items[i].Subject }
	s.list.Selected = &s.selected
	options := todoOptions()
	p := token.Of()
	var list ui.Element
	boxFrame(func() {
		// TODO(mygo 1.0): ui.List takes the items and a key in 1.0, not a *ListState: ui.List(items, func(it T) K { … }, func(it T, r ui.ListRow) { … }); what ListState held are the list's methods (.Select, .SelectMany, .FollowEnd, .RowHeight…)
		list = ui.List(&s.list, len(items)).Key("todo").Style(style.Width(style.Fill), style.Height(style.Fill), style.Background(style.Transparent)).Label("Rebase Commits")
		// TODO(mygo 1.0): .Rows is not in 1.0: see docs/ui/migration.md
		list.Rows(func(row ui.ListRow) {
			i := row.Index
			rc := row.Context
			// TODO(mygo 1.0): todoRow reads ui.Current() itself in 1.0, where this call gave it a context taken elsewhere: call it while that window's view, handlers or effects run, or keep the context in a parameter of another type
			el := todoRow()
			switch {
			case row.Selected() && row.ListFocused():
				// TODO(mygo 1.0): .Background is an attribute now: put s.Background(…) in the element's Style, given a signal or a function of the state
				el.Background(p.List.ActiveSelection)
			case row.Selected():
				// TODO(mygo 1.0): .Background is an attribute now: put s.Background(…) in the element's Style, given a signal or a function of the state
				el.Background(p.List.InactiveSelection)
			case row.Hovered():
				// TODO(mygo 1.0): .Background is an attribute now: put s.Background(…) in the element's Style, given a signal or a function of the state
				el.Background(p.List.Hover)
			}
			el.Children(func() {
				// TODO(mygo 1.0): todoRowContent reads ui.Current() itself in 1.0, where this call gave it a context taken elsewhere: call it while that window's view, handlers or effects run, or keep the context in a parameter of another type
				todoRowContent(items[i].OID, s.subject(i), &s.actions[i], options)
			})
		})
	})
	// TODO(mygo 1.0): an element's shortcuts are .OnShortcut(mods, key, fn) in 1.0, or .OnKey(func(ev ui.KeyEvent) bool { … }) returning whether it took the key; window-wide, ui.Shortcut(mods, key, fn)
	if list.Shortcut(ui.Alt, ui.KeyUp) {
		s.selected = moveTodo(s.items, s.actions, s.selected, -1)
	}
	if list.Shortcut(ui.Alt, ui.KeyDown) {
		s.selected = moveTodo(s.items, s.actions, s.selected, 1)
	}
}

func (s *rebaseState) subject(i int) string {
	if msg, ok := s.messages[s.items[i].OID]; ok && s.actions[i] == string(git.ActionReword) {
		return git.FirstLine(msg)
	}
	return s.items[i].Subject
}

func (g *Git) rewordEditor() {
	s := &g.rebase
	if s.selected < 0 || s.selected >= len(s.items) || s.actions[s.selected] != string(git.ActionReword) {
		return
	}
	it := s.items[s.selected]
	msg, ok := s.messages[it.OID]
	if !ok {
		msg = it.Subject
	}
	secondary("New message for " + shortHash(it.OID))
	in := field.TextArea("New Commit Message", &msg, field.AreaOptions{MinLines: rewordMinLines, MaxLines: rewordMaxLines, ID: "reword-" + it.OID})
	if in.Changed() || !ok {
		s.messages[it.OID] = msg
	}
}

func (g *Git) runRebase() {
	s := &g.rebase
	items, err := buildTodo(s.items, s.actions)
	if err != nil {
		return
	}
	messages := map[string]string{}
	for _, it := range items {
		if msg := strings.TrimSpace(s.messages[it.OID]); it.Action == git.ActionReword && msg != "" {
			messages[it.OID] = msg
		}
	}
	onto := s.onto
	s.open = false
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
	// TODO(mygo 1.0): .Padding(token.Space2.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Padding(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	// TODO(mygo 1.0): .Gap(token.GapControl.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	return ui.Row().Style(style.Width(style.Fill), style.Padding(token.Space2.Px(), token.PadRow.Px()), style.Gap(token.GapControl.Px()), style.Align(style.Center))
}

func todoRowContent(oid, subject string, choice *string, options []action.Option[string]) {
	p := token.Of()
	// TODO(mygo 1.0): .Width(token.ColumnMedium.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Width(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	ui.Row().Style(style.Width(token.ColumnMedium.Px()), style.NoShrink(true)).Children(func() {
		action.Select("Action for "+shortHash(oid), choice, options, action.SelectOptions{ID: "action"})
	})
	text := token.TextBody.Apply(ui.Text(subject)).TextColor(p.Text.Primary).SingleLine().Grow(1).Shrink(1).MinWidth(0)
	if *choice == string(git.ActionDrop) {
		text.Strikethrough().TextColor(p.Text.Muted)
	}
	secondary(shortHash(oid)).Style(style.SingleLine(true), style.NoShrink(true))
}
