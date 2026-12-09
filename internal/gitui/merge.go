package gitui

import (
	"context"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"slices"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/findwidget"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/plural"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	mergeFileMode    = 0o644
	scrollIdleFrames = 30
	keyNextConflict  = "F7"
	keyPrevConflict  = "\u21e7F7"
	keyAcceptLeft    = "\u2303\u21e7\u2192"
	keyAcceptRight   = "\u2303\u21e7\u2190"
	acceptMods       = ui.Ctrl | ui.Shift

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
	g          *Git
	rel        string
	id         string
	loading    *ui.Signal[bool]
	err        *ui.Signal[error]
	built      *ui.Signal[int]
	rev        *ui.Signal[int]
	current    *ui.Signal[int]
	scroll     *ui.Signal[int]
	mergeSplit *ui.Signal[float32]
	rowSplit   *ui.Signal[float32]
	gen        int
	model      *mergeModel
	ours       *editor.State
	result     *editor.State
	theirs     *editor.State
	version    uint64
	rebasing   bool
	focus      bool
	keysBase   []editor.Binding
	keys       []editor.Binding
	scrollLoop *ui.FrameLoop

	placeholder *mergeTool
}

func newMergeTool(g *Git, rel, id string) *mergeTool {
	return &mergeTool{
		g: g, rel: rel, id: id,
		loading:    ui.NewSignal(false),
		err:        ui.NewSignalFunc[error](nil, nil),
		built:      ui.NewSignal(0),
		rev:        ui.NewSignal(0),
		current:    ui.NewSignal(0),
		scroll:     ui.NewSignal(0),
		mergeSplit: ui.NewSignal(splitOrDefault(g.layout.MergeSplit, mergeSplitDefault)),
		rowSplit:   ui.NewSignal(splitOrDefault(g.layout.ResultSplit, resultSplitDefault)),
	}
}

func splitOrDefault(v, fallback float32) float32 {
	if v > 0 {
		return v
	}
	return fallback
}

func followSplit(size *ui.Signal[float32], dst *float32) {
	first := true
	ui.Watch(size.Get, func(v, _ float32) {
		if first {
			first = false
			return
		}
		*dst = v
	})
}

func (g *Git) openMergeTool(rel string) {
	if !g.ready() {
		return
	}
	id := "git-merge:" + rel
	t, ok := g.mergeTools[id]
	if !ok {
		t = newMergeTool(g, rel, id)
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
	t.loading.Set(true)
	t.err.Set(nil)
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
			t.loading.Set(false)
			t.err.Set(err)
			if err == nil {
				t.setup(string(base), string(ours), string(theirs))
			}
		})
	})
}

func (t *mergeTool) setup(base, ours, theirs string) {
	t.build(base, ours, theirs)
	t.current.Set(0)
	t.rev.Set(t.rev.Peek() + 1)
	t.built.Set(t.built.Peek() + 1)
}

func (t *mergeTool) build(base, ours, theirs string) {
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
	t.rev.Set(t.rev.Peek() + 1)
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

type mergeBody struct {
	err   string
	built int
}

func (t *mergeTool) bodyKey() mergeBody {
	k := mergeBody{built: t.built.Get()}
	if err := t.err.Get(); err != nil {
		k.err = err.Error()
	}
	return k
}

func (t *mergeTool) step(step int) {
	if t.model != nil {
		t.move(t.model.changes(), step)
	}
}

func (t *mergeTool) take(choice mergeChoice) {
	if t.model != nil {
		t.acceptCurrent(choice)
	}
}

func (t *mergeTool) view() {
	col := ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill))
	col.OnShortcut(0, ui.KeyF7, func() { t.step(1) })
	col.OnShortcut(ui.Shift, ui.KeyF7, func() { t.step(-1) })
	col.OnShortcut(acceptMods, ui.KeyRight, func() { t.take(choiceOurs) })
	col.OnShortcut(acceptMods, ui.KeyLeft, func() { t.take(choiceTheirs) })
	col.Children(func() {
		ui.DynamicOn(t.bodyKey, func(k mergeBody) {
			err := t.err.Peek()
			switch {
			case err != nil && (errors.Is(err, errBinary) || errors.Is(err, errTooLarge)):
				emptyState("Cannot merge this file", err.Error()+" Use Accept Yours or Accept Theirs in the Conflicts dialog.")
			case err != nil:
				errorState("Cannot load the conflict", err, t.load)
			case k.built == 0:
				t.skeleton()
			default:
				t.toolbar()
				t.panes()
			}
		})
	})
}

func (t *mergeTool) changeList() []int {
	t.rev.Get()
	return t.model.changes()
}

func (t *mergeTool) toolbar() {
	m := t.model
	noChanges := func() bool { return len(t.changeList()) == 0 }
	toolbarRow("Merge Toolbar", func() {
		status := func() string {
			t.rev.Get()
			if left := m.unresolved(); left > 0 {
				return plural.Count(left, "conflict", "conflicts") + " left"
			}
			return "All conflicts are resolved"
		}
		token.TextLabel.Apply(ui.Text(status)).Style(s.TextColor(token.Of().Text.Primary), s.SingleLine(true), s.Shrink(0)).Role(ui.RoleStatus)
		iconButton("Previous Change", icons.ChevronUp, noChanges, func() { t.step(-1) }, keyPrevConflict)
		iconButton("Next Change", icons.ChevronDown, noChanges, func() { t.step(1) }, keyNextConflict)
		design.Spacer()
		ghshared.SmallButton("Apply Non-Conflicting Changes", nil).OnClick(func() { t.act(func() { m.applyNonConflicting(true, true) }) })
		ghshared.SmallButton("Accept Left", nil).OnClick(func() { t.act(func() { m.acceptAll(true) }) })
		ghshared.SmallButton("Accept Right", nil).OnClick(func() { t.act(func() { m.acceptAll(false) }) })
		action.Button("Apply", action.ButtonOptions{Variant: action.Primary, Small: true, Disabled: t.g.isBusy}).OnClick(t.apply)
	})
}

func (t *mergeTool) move(changes []int, step int) {
	if len(changes) == 0 {
		return
	}
	current := t.current.Peek()
	pos := 0
	for i, ch := range changes {
		if ch == current {
			pos = (i + step + len(changes)) % len(changes)
			break
		}
	}
	t.current.Set(changes[pos])
	r := t.model.ranges(sideResult)[changes[pos]]
	t.result.ScrollTo(r.start)
	if t.scrollLoop != nil {
		t.scrollLoop.Start()
	}
}

func (t *mergeTool) acceptCurrent(choice mergeChoice) {
	changes := t.model.changes()
	if len(changes) == 0 {
		return
	}
	if !slices.Contains(changes, t.current.Peek()) {
		t.current.Set(changes[0])
	}
	idx := t.current.Peek()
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

type mergeShade struct {
	rev      int
	pristine bool
}

func (t *mergeTool) shade() mergeShade {
	return mergeShade{rev: t.rev.Get(), pristine: t.result.Buffer.Version() == t.version}
}

func (t *mergeTool) applyShade(v mergeShade, _ mergeShade) {
	t.ours.LineBackgrounds = t.backgrounds(sideOurs)
	t.theirs.LineBackgrounds = t.backgrounds(sideTheirs)
	t.ours.Refresh()
	t.theirs.Refresh()
	if v.pristine {
		t.result.LineBackgrounds = t.backgrounds(sideResult)
		t.result.Refresh()
	}
}

func (t *mergeTool) watchScroll() {
	last := [2]float64{t.ours.ScrollY(), t.theirs.ScrollY()}
	idle := 0
	t.scrollLoop = ui.OnFrame(func(ui.Frame) bool {
		now := [2]float64{t.ours.ScrollY(), t.theirs.ScrollY()}
		if now != last {
			last, idle = now, 0
			t.scroll.Set(t.scroll.Peek() + 1)
			return true
		}
		idle++
		return idle < scrollIdleFrames
	})
}

func (t *mergeTool) panes() {
	left, right := t.sideNames()
	l := &t.g.layout
	followSplit(t.mergeSplit, &l.MergeSplit)
	followSplit(t.rowSplit, &l.ResultSplit)
	ui.Watch(t.shade, t.applyShade)
	t.watchScroll()
	wake := func(ui.InputEvent) { t.scrollLoop.Start() }
	awake := func(body func()) { ui.Row().Style(s.Width(s.Fill), s.Height(s.Fill)).ObserveInput(wake).Children(body) }
	ui.SplitPercent(t.mergeSplit, func() {
		awake(func() {
			t.pane(left, t.ours)
			t.arrows(t.ours, sideOurs, icons.ChevronRight, choiceOurs)
		})
	}, func() {
		ui.SplitPercent(t.rowSplit, func() {
			ui.Row().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() { t.pane("Result", t.result) })
		}, func() {
			awake(func() {
				t.arrows(t.theirs, sideTheirs, icons.ChevronLeft, choiceTheirs)
				t.pane(right, t.theirs)
			})
		}).Reset(resultSplitDefault).Style(s.Width(s.Fill), s.Height(s.Fill))
	}).Reset(mergeSplitDefault).Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0))
}

func (t *mergeTool) pane(title string, st *editor.State) {
	ui.Column().Style(s.Grow(1), s.Basis(0), s.Height(s.Fill), s.MinWidth(0)).Children(func() {
		ui.Row().Style(s.Height(token.HeaderHeight.Px()), s.Width(s.Fill), s.Padding(token.Space0.Px(), token.PadRow.Px()), s.Align(s.Center)).Children(func() {
			token.TextCaption.Apply(ui.Text(title)).Style(s.FontWeight(s.Weight(token.WeightSemibold)), s.TextColor(token.Of().Text.Secondary), s.SingleLine(true))
		})
		t.g.h.ConfigureEditor(st, t.g.paths.abs(t.rel))
		st.Bindings = t.mergeKeys(st.Bindings)
		feedback.SkeletonEditor(st)
		ed := editor.View(st).Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0)).Label(title)
		if st == t.result && t.focus {
			ed.AutoFocus()
			t.focus = false
		}
	})
}

func (t *mergeTool) arrows(st *editor.State, side mergeSide, icon *ui.SVG, choice mergeChoice) {
	ui.Column().Style(s.Width(token.ControlHeight.Px()), s.Height(s.Fill), s.NoShrink(true)).Children(func() {
		ui.Box().Style(s.Height(token.HeaderHeight.Px()), s.NoShrink(true))
		ui.Box().Style(s.Grow(1), s.Width(s.Fill), s.Overflow(s.Clip)).Children(func() {
			ui.Dynamic(func() { t.arrowButtons(st, side, icon, choice) })
		})
	})
}

func (t *mergeTool) arrowButtons(st *editor.State, side mergeSide, icon *ui.SVG, choice mergeChoice) {
	ranges := t.model.ranges(side)
	current := t.current.Get()
	inset := (token.ControlHeight.Px() - token.IconButtonSize.Px()) / half
	for _, i := range t.changeList() {
		r := ranges[i]
		if r.end == r.start && t.model.chunks[i].Kind != git.ChunkConflict {
			continue
		}
		label := fmt.Sprintf("Accept change %d from %s", i+1, sideLabel(side))
		keys := ""
		if i == current {
			keys = acceptKeys[side]
		}
		line := r.start
		b := action.IconButton(icon, label, action.IconOptions{Keys: keys}).OnClick(func() {
			t.current.Set(i)
			t.act(func() { t.model.choose(i, choice) })
		})
		b.Style(s.Position(s.Absolute), s.Left(inset), s.Dynamic(func() s.Attr {
			t.scroll.Get()
			y := float32(st.LineTop(line) - st.ScrollY())
			if y < 0 {
				return s.Of(s.Invisible(true), s.Top(0))
			}
			return s.Of(s.Invisible(false), s.Top(y))
		}))
		b.ContextMenu(func(m *ui.Menu) {
			m.Item("Ignore Change").OnClick(func() {
				t.act(func() { t.model.choose(i, choiceNone) })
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
