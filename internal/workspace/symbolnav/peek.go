package symbolnav

import (
	"math"
	"slices"
	"strconv"
	"time"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/focus"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/host"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/search/finder"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	peekLabel     = "Peek"
	resultsLabel  = "Peek results"
	previewLabel  = "Peek preview"
	closeLabel    = "Close Peek"
	closeKeys     = "Esc"
	loadingLabel  = "Loading..."
	definitionTag = "Definition"
	heightLabel   = "Resize Peek"
	splitLabel    = "Resize Peek Results"
	layoutKey     = "symbolnav.peek"
)

type peekLayout struct {
	Height int `json:"height,omitempty"`
	List   int `json:"list,omitempty"`
}

type Env struct {
	Host  host.Host
	Open  func(loc finder.Location, o finder.OpenOptions)
	Focus func()

	WindowKeys focus.Keys
}

type Anchor struct {
	Area   ui.Rect
	Top    float32
	Bottom float32
}

type row struct {
	file  *finder.FileNode
	match int
}

type focusTarget uint8

const (
	focusNone focusTarget = iota
	focusList
	focusPreview
)

type Peek struct {
	env      Env
	open     *ui.Signal[bool]
	loading  *ui.Signal[bool]
	waited   *ui.Signal[bool]
	begun    *ui.Signal[int]
	since    time.Time
	delay    time.Duration
	kind     Kind
	word     string
	res      *ui.Signal[Result]
	rows     *ui.Signal[[]row]
	selected *ui.Signal[row]
	shown    row
	results  *ui.ListElement[row, row]
	preview  *preview
	focus    focusTarget
	layout   *ui.Signal[peekLayout]
}

func New(env Env) *Peek {
	p := &Peek{
		env:      env,
		open:     ui.NewSignal(false),
		loading:  ui.NewSignal(false),
		waited:   ui.NewSignal(false),
		begun:    ui.NewSignal(0),
		res:      ui.NewSignalFunc(Result{}, nil),
		rows:     ui.NewSignalFunc[[]row](nil, slices.Equal),
		selected: ui.NewSignal(row{}),
		preview:  newPreview(env),
	}
	var saved peekLayout
	if env.Host != nil {
		env.Host.ProjectState().Load(layoutKey, &saved)
	}
	p.layout = ui.NewSignal(saved)
	if env.Host != nil {
		env.Host.ProjectState().Track(layoutKey, func() any { return p.layout.Peek() })
	}
	return p
}

func (p *Peek) Visible() bool { return p.open.Get() }

func (p *Peek) Begin(kind Kind, word string, delay time.Duration) {
	p.Close()
	p.since, p.delay, p.kind, p.word = time.Now(), delay, kind, word
	p.waited.Set(delay <= 0)
	p.loading.Set(true)
	p.open.Set(true)
	p.begun.Set(p.begun.Peek() + 1)
}

func (p *Peek) Show(res Result, near Near) {
	if !p.open.Peek() {
		return
	}
	var rows []row
	for _, f := range res.Files {
		rows = append(rows, row{file: f, match: -1})
		for i := range f.Matches {
			rows = append(rows, row{file: f, match: i})
		}
	}
	fi, mi := res.Nearest(near)
	p.shown, p.focus = row{}, focusPreview
	if res.Total > 1 {
		p.focus = focusList
	}
	p.res.Set(res)
	p.rows.Set(rows)
	p.selected.Set(rowOf(rows, res, fi, mi))
	p.loading.Set(false)
	p.reveal()
	p.syncPreview()
}

func rowOf(rows []row, res Result, file, match int) row {
	for _, r := range rows {
		if r.match == match && r.file == res.Files[file] {
			return r
		}
	}
	if len(rows) == 0 {
		return row{}
	}
	return rows[0]
}

func (p *Peek) Close() {
	p.open.Set(false)
	p.loading.Set(false)
	p.shown, p.focus = row{}, focusNone
	p.res.Set(Result{})
	p.rows.Set(nil)
	p.selected.Set(row{})
	p.preview.reset()
}

func (p *Peek) Step(delta int) {
	rows := p.rows.Peek()
	n := len(rows)
	if !p.open.Peek() || p.loading.Peek() || n == 0 {
		return
	}
	step := 1
	if delta < 0 {
		step = -1
	}
	at := slices.Index(rows, p.selected.Peek())
	for i := 1; i <= n; i++ {
		if r := rows[((at+step*i)%n+n)%n]; r.match >= 0 {
			p.selected.Set(r)
			break
		}
	}
	p.reveal()
	p.syncPreview()
}

func (p *Peek) reveal() {
	if p.results == nil {
		return
	}
	if i := slices.Index(p.rows.Peek(), p.selected.Peek()); i >= 0 {
		p.results.ScrollTo(i, 0)
	}
}

func (p *Peek) current() (row, bool) {
	r := p.selected.Get()
	return r, r.file != nil && r.match >= 0
}

func (p *Peek) syncPreview() {
	r, ok := p.current()
	if !ok || r == p.shown {
		return
	}
	p.shown = r
	p.preview.show(p.res.Peek(), r.file, r.match, p.Dismiss)
}

func (p *Peek) Dismiss() {
	p.Close()
	p.env.Focus()
}

func (p *Peek) openCurrent(side bool) {
	r, ok := p.current()
	if !ok {
		return
	}
	loc := p.res.Peek().Location(r.file, r.match)
	p.Close()
	p.env.Open(loc, finder.OpenOptions{Preview: true, Focus: true, Side: side})
}

func (p *Peek) takeFocus(target focusTarget) bool {
	if p.focus != target {
		return false
	}
	p.focus = focusNone
	return true
}

func whole(v float32) float32 { return float32(math.Round(float64(v))) }

func place(a Anchor, want float32) (y, h float32) {
	areaBottom := a.Area.Y + a.Area.H
	top, bottom := min(max(a.Top, a.Area.Y), areaBottom), min(max(a.Bottom, a.Area.Y), areaBottom)
	below, above := areaBottom-bottom, top-a.Area.Y
	switch {
	case below >= want:
		return whole(bottom), want
	case above >= want:
		return whole(top - want), want
	case max(below, above) < token.PaneMinHeight.Px():
		return whole(a.Area.Y), min(want, a.Area.H)
	case below >= above:
		return whole(bottom), whole(below)
	}
	return whole(a.Area.Y), whole(above)
}

type spot struct {
	area ui.Rect
	y, h float32
}

func (p *Peek) spot(anchor func() Anchor) spot {
	a := anchor()
	y, h := place(a, p.height())
	return spot{area: a.Area, y: y, h: h}
}

var (
	panelShape = s.Of(s.Position(s.Absolute), s.ZIndex(token.LayerPopover.Z()),
		s.BorderWidth(token.BorderWidth.Px(), 0, token.BorderWidth.Px(), 0))
	headerShape = s.Of(s.Width(s.Fill), s.Height(token.HeaderHeight.Px()), s.NoShrink(true), s.Align(s.Center),
		s.Padding(0, token.PadRow.Px()), s.Gap(token.GapControl.Px()))
	titleShape    = s.Of(s.Grow(1), s.MinWidth(0), s.Align(s.Center), s.Gap(token.GapRowIcon.Px()))
	bodyShape     = s.Of(s.Grow(1), s.Width(s.Fill), s.MinHeight(0), s.Align(s.Stretch))
	previewShape  = s.Of(s.Grow(1), s.MinWidth(token.PeekPreviewMinWidth.Px()), s.MinHeight(0), s.Height(s.Fill))
	resultsShape  = s.Of(s.NoShrink(true), s.MinHeight(0), s.Height(s.Fill), s.BorderWidth(0, 0, 0, token.SeparatorWidth.Px()))
	editorShape   = s.Of(s.Grow(1), s.Width(s.Fill), s.MinHeight(0))
	heightSash    = s.Of(s.Left(0), s.Right(0), s.Bottom(0))
	splitSash     = s.Of(s.Left(0), s.Top(0), s.Bottom(0))
	fixedTitle    = s.Of(s.SingleLine(true), s.NoShrink(true))
	shrinkingText = s.Of(s.SingleLine(true), s.MinWidth(0), s.Shrink(1))
)

func (p *Peek) View(anchor func() Anchor) {
	c := ui.Current()
	var cancel func()
	stop := func() {
		if cancel != nil {
			cancel()
			cancel = nil
		}
	}
	ui.OnCleanup(stop)
	ui.Watch(p.begun.Get, func(int, int) {
		stop()
		if wait := p.delay - time.Since(p.since); !p.waited.Peek() && wait > 0 {
			cancel = c.After(wait, func() { p.waited.Set(true) })
		}
	})
	ui.Watch(p.selected.Get, func(row, row) { p.syncPreview() })
	shown := func() bool {
		if !p.open.Get() || p.loading.Get() && !p.waited.Get() {
			return false
		}
		a := anchor()
		return a.Area.W > 0 && a.Area.H > 0
	}
	ui.Show(shown, func() { p.panel(anchor) })
}

func (p *Peek) panel(anchor func() Anchor) {
	pal := token.Of()
	ui.Overlay(func() {
		panel := ui.Column().Style(panelShape, s.Background(pal.Layer.Editor), s.BorderColor(pal.Accent.Focus), s.Dynamic(func() s.Attr {
			at := p.spot(anchor)
			return s.Of(s.Left(whole(at.area.X)), s.Top(at.y), s.Width(whole(at.area.W)), s.Height(at.h))
		})).Role(ui.RoleDialog).Label(peekLabel)
		token.ElevationPopover.Apply(panel, pal)
		p.env.WindowKeys.Watch(panel)
		panel.OverlayShortcut(0, ui.KeyEscape, p.Dismiss).OnPressOutside(p.Close)
		panel.Children(func() {
			p.env.WindowKeys.Run()
			p.header(pal)
			p.body(pal, anchor)
			pane.Sash(pane.SashOptions{Label: heightLabel, Rows: true, OnResize: func(r pane.SashResult) {
				at := p.spot(anchor)
				p.resizeHeight(r, at.h, at.area.H)
			}}).Style(heightSash)
		})
	})
}

type title struct {
	name, dir, meta string
}

func (p *Peek) title() title {
	r, ok := p.current()
	if !ok || p.loading.Get() {
		return title{name: loadingLabel}
	}
	return title{name: r.file.Name, dir: r.file.Dir, meta: p.kind.Title() + " (" + strconv.Itoa(p.res.Get().Total) + ")"}
}

func (p *Peek) header(pal *token.Palette) {
	ui.Row().Style(headerShape, s.Background(pal.Layer.SectionHeader)).Children(func() {
		ui.Row().Style(titleShape).Children(func() {
			ui.DynamicOn(p.title, func(t title) {
				token.TextStrong.Apply(ui.Text(t.name)).Style(fixedTitle, s.TextColor(pal.Text.Primary))
				if t.dir != "" {
					token.TextLabel.Apply(ui.Text(t.dir)).Style(shrinkingText, s.TextColor(pal.Text.Secondary))
				}
				if t.meta != "" {
					token.TextLabel.Apply(ui.Text(t.meta)).Style(fixedTitle, s.TextColor(pal.Text.Muted))
				}
			})
		})
		action.IconButton(icons.Close, closeLabel, action.IconOptions{Keys: closeKeys}).OnClick(p.Dismiss)
	})
}

func (p *Peek) height() float32 {
	if l := p.layout.Get(); l.Height > 0 {
		return float32(l.Height)
	}
	return token.ReferencePeekHeight.Px()
}

func (p *Peek) resizeHeight(r pane.SashResult, current, room float32) {
	l := p.layout.Peek()
	switch {
	case r.Reset:
		l.Height = 0
	case r.Delta != 0:
		l.Height = int(max(min(whole(current+r.Delta), room), token.PaneMinHeight.Px()))
	default:
		return
	}
	p.layout.Set(l)
}

func (p *Peek) resizeList(r pane.SashResult, total float32) {
	l := p.layout.Peek()
	switch {
	case r.Reset:
		l.List = 0
	case r.Delta != 0:
		l.List = int(listWidth(total, listWidth(total, float32(l.List))-whole(r.Delta)))
	default:
		return
	}
	p.layout.Set(l)
}

func listWidth(total, want float32) float32 {
	if want <= 0 {
		want = whole(total * token.PeekListShare / (token.PeekListShare + token.PeekPreviewShare))
	}
	return max(min(want, total-token.PeekPreviewMinWidth.Px()), token.PeekListMinWidth.Px())
}

type bodyKey struct {
	loading, list bool
}

func (p *Peek) body(pal *token.Palette, anchor func() Anchor) {
	ui.DynamicOn(func() bodyKey { return bodyKey{loading: p.loading.Get(), list: p.res.Get().Total > 1} }, func(k bodyKey) {
		if k.loading {
			p.previewSkeleton()
			return
		}
		ui.Row().Style(bodyShape).Children(func() {
			ui.Column().Style(previewShape).Children(p.previewPane)
			if !k.list {
				return
			}
			width := func() float32 { return listWidth(anchor().Area.W, float32(p.layout.Get().List)) }
			ui.Column().Style(resultsShape, s.Width(width), s.Background(pal.Layer.SideBar), s.BorderColor(pal.Border.Section)).Children(func() {
				p.resultsList(pal)
				pane.Sash(pane.SashOptions{Label: splitLabel, OnResize: func(r pane.SashResult) { p.resizeList(r, anchor().Area.W) }}).Style(splitSash)
			})
		})
	})
}

func (p *Peek) previewPane() {
	ui.DynamicOn(p.preview.state.Get, func(v previewState) {
		switch {
		case v.loading:
			p.previewSkeleton()
		case v.st == nil:
			feedback.Empty(feedback.EmptyOptions{Title: v.message})
		default:
			view := editor.View(v.st).Style(editorShape).Label(previewLabel)
			if p.takeFocus(focusPreview) {
				view.AutoFocus()
			}
		}
	})
}

func (p *Peek) previewSkeleton() {
	feedback.CodeSkeleton(loadingLabel, feedback.SkeletonCodeLines, func(st *editor.State) { p.env.Host.ConfigureEditor(st, "") })
}

func (p *Peek) resultsList(pal *token.Palette) {
	l := list.View(p.rows, func(r row) row { return r }, list.ViewOptions[row, row]{Label: resultsLabel, Tree: true, Select: p.selected},
		func(r row) list.Item { return p.item(pal, r) })
	l.Header(func(r row) bool { return r.match < 0 }).OnActivate(func(row) { p.openCurrent(false) })
	l.OnShortcut(ui.Cmd, ui.KeyEnter, func() { p.openCurrent(true) })
	p.results = l
	ui.OnCleanup(func() {
		if p.results == l {
			p.results = nil
		}
	})
	p.reveal()
	if p.takeFocus(focusList) {
		l.AutoFocus()
	}
}

func (p *Peek) item(pal *token.Palette, r row) list.Item {
	if r.match < 0 {
		return finder.FileItem(r.file)
	}
	it := finder.MatchItem(pal, r.file.Matches[r.match])
	if p.res.Peek().Definition(r.file, r.match) {
		it.Aside = definitionTag
	}
	return it
}
