package gitui

import (
	"context"
	"errors"
	"fmt"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"io/fs"
	"os"
	"slices"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/findwidget"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/plural"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	mergeFileMode   = 0o644
	keyNextConflict = "F7"
	keyPrevConflict = "\u21e7F7"
	keyAcceptLeft   = "\u2303\u21e7\u2192"
	keyAcceptRight  = "\u2303\u21e7\u2190"
	acceptMods      = ui.Ctrl | ui.Shift

	fullPercent        float32 = 100
	mergePaneCount             = 3
	mergeSplitDefault          = fullPercent / mergePaneCount
	resultSplitDefault         = fullPercent / half
)

var mergeKeysOff = []editor.Binding{
	{Mods: acceptMods, Key: ui.KeyLeft, Command: editor.NoCommand},
	{Mods: acceptMods, Key: ui.KeyRight, Command: editor.NoCommand},
}

type mergeTool struct {
	g        *Git
	rel      string
	id       string
	loading  bool
	err      error
	gen      int
	model    *mergeModel
	ours     *editor.State
	result   *editor.State
	theirs   *editor.State
	version  uint64
	current  int
	rebasing bool
	focus    bool
	keysBase []editor.Binding
	keys     []editor.Binding

	placeholder *mergeTool
}

func (g *Git) openMergeTool(rel string) {
	if !g.ready() {
		return
	}
	id := "git-merge:" + rel
	t, ok := g.mergeTools[id]
	if !ok {
		t = &mergeTool{g: g, rel: rel, id: id}
		g.mergeTools[id] = t
	}
	t.rebasing = g.rebasing()
	t.focus = true
	t.load()
	name, _ := splitPath(rel)
	g.h.OpenView(id, "Merge: "+name, t.view)
}

func (t *mergeTool) load() {
	g := t.g
	t.gen++
	gen, r, rel := t.gen, g.repo, t.rel
	t.loading, t.err = true, nil
	applog.Go(func() {
		base, ours, theirs, err := r.MergeVersions(g.ctx, rel)
		if err == nil {
			for _, data := range [][]byte{base, ours, theirs} {
				if err = checkText(data); err != nil {
					break
				}
			}
		}
		g.post(func() {
			if gen != t.gen {
				return
			}
			t.loading, t.err = false, err
			if err == nil {
				t.setup(string(base), string(ours), string(theirs))
			}
		})
	})
}

func (t *mergeTool) setup(base, ours, theirs string) {
	lang := t.g.h.Language(t.g.paths.abs(t.rel), ours)
	pane := func(text string, readOnly bool) *editor.State {
		buf := editor.NewBuffer(text)
		buf.SetLanguage(lang)
		return &editor.State{Buffer: buf, ReadOnly: readOnly, RenderFindBar: findwidget.Render}
	}
	t.model = newMergeModel(base, ours, theirs)
	t.ours, t.theirs = pane(ours, true), pane(theirs, true)
	t.result = pane(t.model.result(), false)
	t.version = t.result.Buffer.Version()
	t.current = 0
}

func (t *mergeTool) sideNames() (string, string) {
	if t.rebasing {
		return "Upstream (rebasing onto)", "Your commit"
	}
	return "Yours (local)", "Theirs (incoming)"
}

func (t *mergeTool) regenerate() {
	text := t.model.result()
	t.result.Buffer.Set(text)
	t.version = t.result.Buffer.Version()
}

func (t *mergeTool) act(fn func()) {
	if t.result.Buffer.Version() == t.version {
		fn()
		t.regenerate()
		return
	}
	t.g.confirm(question{
		message:     "Discard your manual edits of the result?",
		detail:      "This action builds the result again from the chosen changes.",
		action:      "Discard Edits",
		destructive: true,
	}, func() {
		fn()
		t.regenerate()
	})
}

func (t *mergeTool) view() {
	col := ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill))
	if t.model != nil {
		col.OnShortcut(0, ui.KeyF7, func() { t.move(t.model.changes(), 1) })
		col.OnShortcut(ui.Shift, ui.KeyF7, func() { t.move(t.model.changes(), -1) })
		col.OnShortcut(acceptMods, ui.KeyRight, func() { t.acceptCurrent(choiceOurs) })
		col.OnShortcut(acceptMods, ui.KeyLeft, func() { t.acceptCurrent(choiceTheirs) })
	}
	col.Children(func() {
		switch {
		case t.err != nil && (errors.Is(t.err, errBinary) || errors.Is(t.err, errTooLarge)):
			emptyState("Cannot merge this file", t.err.Error()+" Use Accept Yours or Accept Theirs in the Conflicts dialog.")
		case t.err != nil:
			errorState("Cannot load the conflict", t.err, t.load)
		case t.model == nil:
			t.skeleton()
		default:
			t.toolbar()
			t.panes()
		}
	})
}

func (t *mergeTool) toolbar() {
	m := t.model
	changes := m.changes()
	busy := t.g.busy.Get() != ""
	toolbarRow("Merge Toolbar", func() {
		left := m.unresolved()
		status := "All conflicts are resolved"
		if left > 0 {
			status = plural.Count(left, "conflict", "conflicts") + " left"
		}
		token.TextLabel.Apply(ui.Text(status)).TextColor(token.Of().Text.Primary).SingleLine().Shrink(0).Role(ui.RoleStatus)
		if iconButton("Previous Change", icons.ChevronUp, len(changes) == 0, keyPrevConflict) {
			t.move(changes, -1)
		}
		if iconButton("Next Change", icons.ChevronDown, len(changes) == 0, keyNextConflict) {
			t.move(changes, 1)
		}
		design.Spacer()
		if smallButton("Apply Non-Conflicting Changes", false) {
			t.act(func() { m.applyNonConflicting(true, true) })
		}
		if smallButton("Accept Left", false) {
			t.act(func() { m.acceptAll(true) })
		}
		if smallButton("Accept Right", false) {
			t.act(func() { m.acceptAll(false) })
		}
		if action.Button("Apply", action.ButtonOptions{Variant: action.Primary, Small: true, Disabled: busy}).Clicked() && !busy {
			t.apply()
		}
	})
}

func (t *mergeTool) move(changes []int, step int) {
	if len(changes) == 0 {
		return
	}
	pos := 0
	for i, ch := range changes {
		if ch == t.current {
			pos = (i + step + len(changes)) % len(changes)
			break
		}
	}
	t.current = changes[pos]
	r := t.model.ranges(sideResult)[t.current]
	t.result.ScrollTo(r.start)
}

func (t *mergeTool) acceptCurrent(choice mergeChoice) {
	changes := t.model.changes()
	if len(changes) == 0 {
		return
	}
	if !slices.Contains(changes, t.current) {
		t.current = changes[0]
	}
	idx := t.current
	t.act(func() { t.model.choose(idx, choice) })
}

func (t *mergeTool) mergeKeys(base []editor.Binding) []editor.Binding {
	if t.keys == nil || len(base) != len(t.keysBase) || len(base) > 0 && &base[0] != &t.keysBase[0] {
		t.keysBase, t.keys = base, append(slices.Clip(base), mergeKeysOff...)
	}
	return t.keys
}

func (t *mergeTool) chunkColor(i int) s.Color {
	p := token.Of()
	ch := t.model.chunks[i]
	switch {
	case ch.Kind == git.ChunkConflict && t.model.choices[i] == choiceNone:
		return p.Severity.ErrorBackground
	case t.model.choices[i] != choiceNone:
		return p.Diff.InsertedLine
	}
	return p.Severity.InfoBackground
}

func (t *mergeTool) backgrounds(side mergeSide) []editor.LineBackground {
	ranges := t.model.ranges(side)
	var out []editor.LineBackground
	for _, i := range t.model.changes() {
		r := ranges[i]
		if r.end > r.start {
			out = append(out, editor.LineBackground{First: r.start, Last: r.end - 1, Color: t.chunkColor(i)})
		}
	}
	return out
}

func (t *mergeTool) panes() {
	left, right := t.sideNames()
	t.ours.LineBackgrounds = t.backgrounds(sideOurs)
	t.theirs.LineBackgrounds = t.backgrounds(sideTheirs)
	if t.result.Buffer.Version() == t.version {
		t.result.LineBackgrounds = t.backgrounds(sideResult)
	}
	l := &t.g.layout
	// TODO(mygo 1.0): ui.SplitPercent takes a signal in 1.0, not a pointer: keep l.MergeSplit in a *ui.Signal and pass it
	// TODO(mygo 1.0): SplitReset is a split's .Reset in 1.0, called before Style
	ui.SplitPercent(&l.MergeSplit, func() {
		ui.Row().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
			t.pane(left, t.ours)
			t.arrows(t.ours, sideOurs, icons.ChevronRight, choiceOurs)
		})
	}, func() {
		// TODO(mygo 1.0): ui.SplitPercent takes a signal in 1.0, not a pointer: keep l.ResultSplit in a *ui.Signal and pass it
		ui.SplitPercent(&l.ResultSplit, func() {
			ui.Row().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() { t.pane("Result", t.result) })
		}, func() {
			ui.Row().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
				t.arrows(t.theirs, sideTheirs, icons.ChevronLeft, choiceTheirs)
				t.pane(right, t.theirs)
			})
		}).SplitReset(resultSplitDefault).Style(s.Width(s.Fill), s.Height(s.Fill))
	}).SplitReset(mergeSplitDefault).Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0))
}

func (t *mergeTool) pane(title string, st *editor.State) {
	c := ui.Current()
	ui.Column().Key(title).Style(s.Grow(1), s.Basis(0), s.Height(s.Fill), s.MinWidth(0)).Children(func() {
		// TODO(mygo 1.0): .Height(token.HeaderHeight.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Height(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		// TODO(mygo 1.0): .Padding(token.Space0.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Padding(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		ui.Row().Style(s.Height(token.HeaderHeight.Px()), s.Width(s.Fill), s.Padding(token.Space0.Px(), token.PadRow.Px()), s.Align(s.Center)).Children(func() {
			token.TextCaption.Apply(ui.Text(title)).FontWeight(token.WeightSemibold).TextColor(token.Of().Text.Secondary).SingleLine()
		})
		t.g.h.ConfigureEditor(st, t.g.paths.abs(t.rel))
		st.Bindings = t.mergeKeys(st.Bindings)
		feedback.SkeletonEditor(st)
		// TODO(mygo 1.0): c.Key is gone: give an element its key with .Key(k), and keyed rows with ui.For
		ed := editor.View(c.Key("editor"), st).Grow(1).FillWidth().MinHeight(0).Label(title)
		if st == t.result && t.focus {
			ed.Focus()
			t.focus = false
		}
	})
}

func (t *mergeTool) arrows(st *editor.State, side mergeSide, icon *ui.SVG, choice mergeChoice) {
	// TODO(mygo 1.0): .Width(token.ControlHeight.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Width(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	ui.Column().Key(side).Style(s.Width(token.ControlHeight.Px()), s.Height(s.Fill), s.NoShrink(true)).Children(func() {
		// TODO(mygo 1.0): .Height(token.HeaderHeight.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Height(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		ui.Box().Style(s.Height(token.HeaderHeight.Px()), s.NoShrink(true))
		ui.Box().Style(s.Grow(1), s.Width(s.Fill), s.Overflow(s.Clip)).Children(func() { t.arrowButtons(st, side, icon, choice) })
	})
}

func (t *mergeTool) arrowButtons(st *editor.State, side mergeSide, icon *ui.SVG, choice mergeChoice) {
	ranges := t.model.ranges(side)
	inset := (token.ControlHeight.Px() - token.IconButtonSize.Px()) / half
	for _, i := range t.model.changes() {
		r := ranges[i]
		if r.end == r.start && t.model.chunks[i].Kind != git.ChunkConflict {
			continue
		}
		y := float32(st.LineTop(r.start) - st.ScrollY())
		if y < 0 {
			continue
		}
		label := fmt.Sprintf("Accept change %d from %s", i+1, sideLabel(side))
		keys := ""
		if i == t.current {
			keys = acceptKeys[side]
		}
		b := action.IconButton(icon, label, action.IconOptions{Keys: keys}).Absolute().Top(y).Left(inset)
		if b.Clicked() {
			idx := i
			t.current = idx
			t.act(func() { t.model.choose(idx, choice) })
		}
		b.ContextMenu(func(m *ui.Menu) {
			idx := i
			m.Item("Ignore Change").OnClick(func() {
				t.act(func() { t.model.choose(idx, choiceNone) })
			})
		})
	}
}

var acceptKeys = map[mergeSide]string{sideOurs: keyAcceptLeft, sideTheirs: keyAcceptRight}

func sideLabel(side mergeSide) string {
	if side == sideOurs {
		return "left"
	}
	return "right"
}

func (t *mergeTool) apply() {
	left := t.model.unresolved()
	if t.result.Buffer.Version() != t.version {
		left = 0
	}
	if left == 0 {
		t.save()
		return
	}
	t.g.confirm(question{
		message: plural.Count(left, "conflict", "conflicts") + " " + plural.Word(left, "is", "are") + " not resolved. Save the result and mark the file as resolved?",
		detail:  "Unresolved changes keep the base version.",
		action:  "Save Anyway",
	}, t.save)
}

func (t *mergeTool) save() {
	g := t.g
	text := t.result.Buffer.String()
	abs := g.paths.abs(t.rel)
	rel := t.rel
	g.doSimple("Resolve Conflict", func(ctx context.Context, r repo) error {
		mode := fs.FileMode(mergeFileMode)
		if info, err := os.Stat(abs); err == nil {
			mode = info.Mode().Perm()
		}
		if err := os.WriteFile(abs, []byte(text), mode); err != nil {
			return fmt.Errorf("write %s: %w", rel, err)
		}
		return r.MarkResolved(ctx, rel)
	}, func() {
		if buf := g.h.Buffer(abs); buf != nil {
			buf.Reset(text)
		}
		delete(g.mergeTools, t.id)
		g.h.CloseView(t.id)
		g.h.Notify("Resolved " + rel)
		if g.conflictCount() <= 1 && g.opState().Kind != git.StateNone {
			g.h.Notify("All conflicts are resolved. Continue the " + g.opState().Kind.String() + ".")
		}
	})
}
