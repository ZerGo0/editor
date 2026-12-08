package viewer

import (
	"errors"
	"fmt"
	"math"
	"os"
	"unicode/utf8"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/scrollbar"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/viewer/hexdump"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	hexPadX          = 12
	hexLineFactor    = 1.5
	hexShapeCacheMax = 1024
	hexMeasureSample = "0"
	hexCopyLimit     = 16 << 20
	hexDumpLabel     = "Hex dump"
	hexUnreadable    = "unreadable"
	hexNoSelection   = "No selection"
)

var (
	bannerShape = style.Of(style.Gap(token.GapControl.Px()), style.Align(style.Center), style.Height(token.ToolbarHeight.Px()),
		style.Padding(0, token.PadRow.Px(), 0, token.PadBarText.Px()), style.NoShrink(true), style.Width(style.Fill), style.BorderWidth(0, 0, token.BorderWidth.Px(), 0))
	gotoShape = style.Of(style.Width(token.FieldWidthSmall.Px()), style.NoShrink(true))
	dumpShape = style.Of(style.Grow(1), style.Width(style.Fill), style.Overflow(style.Clip), style.Cursor(style.CursorText))
)

type shapedText struct {
	draw func(pnt *ui.Painter, x, y float32, color style.Color)
	w, h float32
}

type hexRowPos struct{ hexX, asciiX, y float32 }

type hexCursor struct {
	top           int64
	anchor, caret int64
	hasSel        bool
}

type hexPhase int

const (
	hexShown hexPhase = iota
	hexFailed
	hexLoading
)

type hexPane struct {
	s        *State
	file     *os.File
	src      *hexdump.Source
	layout   hexdump.Layout
	size     *ui.Signal[int64]
	loaded   *ui.Signal[bool]
	err      *ui.Signal[error]
	cur      *ui.Signal[hexCursor]
	pages    *ui.Signal[uint64]
	goTo     *ui.Signal[string]
	goErr    *ui.Signal[string]
	gen      uint64
	goField  *ui.TextInputElement
	dumpEl   ui.Element
	viewW    float32
	viewH    float32
	lineH    float32
	charW    float32
	wheelY   float32
	dragging bool
	bar      scrollbar.Drag
	barStyle ui.ScrollbarStyle
	shapes   map[string]*shapedText
}

func newHexPane(s *State) *hexPane {
	p := &hexPane{
		s: s, shapes: map[string]*shapedText{},
		size: ui.NewSignal[int64](0), loaded: ui.NewSignal(false), err: ui.NewSignal[error](nil), cur: ui.NewSignal(hexCursor{}),
		pages: ui.NewSignal[uint64](0), goTo: ui.NewSignal(""), goErr: ui.NewSignal(""),
	}
	p.load()
	return p
}

type openedFile struct {
	file *os.File
	size int64
}

func (p *hexPane) load() {
	p.gen++
	gen := p.gen
	path := p.s.path
	p.err.Set(nil)
	applog.Go(func() {
		f, err := os.Open(path)
		var info os.FileInfo
		if err == nil {
			info, err = f.Stat()
		}
		var opened openedFile
		if err == nil {
			opened = openedFile{file: f, size: info.Size()}
		} else if f != nil {
			f.Close()
		}
		p.s.h.Update(func() {
			if gen != p.gen || p.s.closed.Load() {
				if opened.file != nil {
					opened.file.Close()
				}
				return
			}
			p.finish(opened, err)
		})
	})
}

func (p *hexPane) finish(opened openedFile, err error) {
	if err != nil {
		p.err.Set(fmt.Errorf("open file: %w", err))
		return
	}
	p.releaseFile()
	p.file = opened.file
	p.src = hexdump.NewSource(opened.file, opened.size, p.pageLoaded)
	p.layout = hexdump.Layout{Digits: hexdump.OffsetDigits(opened.size)}
	c := p.cur.Peek()
	c.top = min(c.top, max(hexdump.Rows(opened.size)-1, 0))
	if c.hasSel && (c.anchor >= opened.size || c.caret >= opened.size) {
		c.hasSel = false
	}
	p.cur.Set(c)
	p.size.Set(opened.size)
	p.pages.Set(p.pages.Peek() + 1)
	p.loaded.Set(true)
}

func (p *hexPane) pageLoaded() {
	p.s.publish(func() { p.pages.Set(p.pages.Peek() + 1) })
}

func (p *hexPane) releaseFile() {
	if p.file != nil {
		p.file.Close()
		p.file, p.src = nil, nil
	}
}

func (p *hexPane) reload() { p.load() }

func (p *hexPane) pause() {}

func (p *hexPane) close() {
	p.gen++
	p.releaseFile()
}

func (p *hexPane) info() string {
	a, b, ok := p.selected()
	if !ok {
		return hexNoSelection
	}
	return joinInfo(fmt.Sprintf("Offset 0x%x (%s)", a, formatCount(a)), fmt.Sprintf("%s bytes selected", formatCount(b-a)))
}

func (p *hexPane) selected() (start, end int64, ok bool) {
	return selectedRange(p.cur.Get(), p.size.Get())
}

func selectedRange(c hexCursor, size int64) (start, end int64, ok bool) {
	if !c.hasSel {
		return 0, 0, false
	}
	return hexdump.Range(c.anchor, c.caret, size)
}

func (p *hexPane) noSelection() bool {
	_, _, ok := p.selected()
	return !ok
}

func (p *hexPane) controls() {
	ui.Show(p.loaded, func() {
		action.Button("Copy Hex", action.ButtonOptions{Variant: action.Ghost, Small: true, Tooltip: "Copy the Selected Bytes as Hex", Keys: "⌘C", Disabled: p.noSelection, ID: "copy-hex"}).
			OnClick(func() { p.copySelection(true) })
		action.Button("Copy Text", action.ButtonOptions{Variant: action.Ghost, Small: true, Tooltip: "Copy the Selected Bytes as Text", Keys: "⇧⌘C", Disabled: p.noSelection, ID: "copy-text"}).
			OnClick(func() { p.copySelection(false) })
	})
}

func (p *hexPane) phase() hexPhase {
	switch {
	case p.err.Get() != nil:
		return hexFailed
	case !p.loaded.Get():
		return hexLoading
	}
	return hexShown
}

func (p *hexPane) body() {
	ui.DynamicOn(p.phase, func(phase hexPhase) {
		switch phase {
		case hexFailed:
			detail.Failed("Cannot read this file", p.err.Peek(), p.load)
		case hexLoading:
			detail.Loading("Reading file")
		default:
			p.banner()
			ui.Show(func() bool { return p.size.Get() == 0 }, func() {
				message("This file is empty", "There are no bytes to show.", "", nil)
			}, p.dump)
		}
	})
}

func (p *hexPane) banner() {
	pal := token.Of()
	ui.Row().Key("banner").Style(bannerShape, style.Background(pal.Layer.Panel), style.BorderColor(pal.Border.Default)).Children(func() {
		design.Text(func() string { return fmt.Sprintf("Binary file, %s bytes.", formatCount(p.size.Get())) }, token.TextLabel)
		if p.s.opts.OpenAsText != nil {
			action.Button("Open as Text Anyway", action.ButtonOptions{Variant: action.Ghost, Small: true, ID: "open-as-text"}).OnClick(p.s.opts.OpenAsText)
		}
		design.Spacer()
		ui.Show(func() bool { return p.goErr.Get() != "" }, func() {
			design.Text(p.goErr.Get, token.TextLabel).Style(style.TextColor(pal.Severity.Error), style.SingleLine(true))
		})
		ui.Column().Key("goto-field").Style(gotoShape).Children(func() {
			p.goField = field.TextInput("Go to offset", p.goTo, field.InputOptions{Placeholder: "Go to offset", Disabled: func() bool { return p.size.Get() == 0 }, ID: "goto"}).
				OnSubmit(p.jump)
			p.goField.OnChange(func() { p.goErr.Set("") })
		})
	})
}

func (p *hexPane) jump() {
	off, err := hexdump.ParseOffset(p.goTo.Peek(), p.size.Peek())
	if err != nil {
		p.goErr.Set(err.Error())
		return
	}
	p.goErr.Set("")
	c := p.cur.Peek()
	c.anchor, c.caret, c.hasSel = off, off, true
	c.top = max(hexdump.RowOf(off)-int64(p.fullRows()/2), 0)
	p.cur.Set(p.clamp(c))
	p.s.focus.Focus()
}

func (p *hexPane) dump() {
	pal := token.Of()
	p.barStyle = token.ScrollbarStyle(pal)
	p.measure()
	e := ui.Box().Key("dump").Style(dumpShape).Focusable().FocusRing(false).Role(ui.RoleGroup).Label(hexDumpLabel).Ref(&p.dumpEl)
	p.s.focusable(e)
	e.OnKey(p.key).OnPointer(p.pointer).OnScroll(p.scroll).Draw(func(pnt *ui.Painter, r ui.Rect) { p.paint(pnt, r, pal) })
	ui.Effect(func() {
		p.cur.Get()
		p.size.Get()
		p.pages.Get()
		e.Repaint()
	})
}

func (p *hexPane) font() style.Attr {
	return style.Of(style.Font(p.s.opts.FontFamily), style.FontSize(p.s.opts.FontSize))
}

func (p *hexPane) measure() {
	if p.lineH != 0 {
		return
	}
	p.lineH = float32(math.Round(float64(p.s.opts.FontSize) * hexLineFactor))
	p.charW = p.shape(hexMeasureSample).w
}

func (p *hexPane) shape(text string) *shapedText {
	if sh, ok := p.shapes[text]; ok {
		return sh
	}
	if len(p.shapes) >= hexShapeCacheMax {
		clear(p.shapes)
	}
	l := ui.ShapeText(text, p.font(), 0)
	sh := &shapedText{w: l.Width, h: l.Height, draw: func(pnt *ui.Painter, x, y float32, color style.Color) { pnt.Text(l, x, y, color) }}
	p.shapes[text] = sh
	return sh
}

func (p *hexPane) fullRows() int { return max(1, int(p.viewH/p.lineH)) }

func (p *hexPane) visibleRows() int { return int(math.Ceil(float64(p.viewH/p.lineH))) + 1 }

func (p *hexPane) paint(pnt *ui.Painter, r ui.Rect, t *token.Palette) {
	p.viewW, p.viewH = r.W, r.H
	pnt.Fill(r, t.Layer.Editor, 0)
	if p.src == nil {
		return
	}
	size, c := p.size.Peek(), p.cur.Peek()
	rows := hexdump.Rows(size)
	x0 := r.X + hexPadX
	hexX := x0 + float32(p.layout.HexStart())*p.charW
	asciiX := x0 + float32(p.layout.ASCIIStart())*p.charW
	selA, selB, hasSel := selectedRange(c, size)
	pageIdx, page, pageErr := int64(-1), []byte(nil), error(nil)
	for i := range p.visibleRows() {
		row := c.top + int64(i)
		if row >= rows {
			break
		}
		y := r.Y + float32(i)*p.lineH
		start, end := hexdump.RowBounds(row, size)
		if idx := hexdump.PageOf(start); idx != pageIdx {
			page, pageErr = p.src.Page(idx)
			pageIdx = idx
		}
		if first, last, ok := rowSelection(start, end, selA, selB); hasSel && ok {
			p.paintSelection(pnt, t.Text.Selection, first, last, hexRowPos{hexX: hexX, asciiX: asciiX, y: y})
		}
		p.drawText(pnt, hexdump.FormatOffset(start, p.layout.Digits), x0, y, t.Text.Muted)
		switch {
		case pageErr == nil:
			base, _ := hexdump.PageBounds(pageIdx, size)
			data := page[start-base : end-base]
			p.drawText(pnt, hexdump.FormatHex(data), hexX, y, t.Text.Primary)
			p.drawText(pnt, hexdump.FormatASCII(data), asciiX, y, t.Text.Primary)
		case !errors.Is(pageErr, hexdump.ErrLoading):
			p.drawText(pnt, hexUnreadable, hexX, y, t.Severity.Error)
		}
	}
	bar := p.scrollbar()
	bar.Box.X, bar.Box.Y = r.X, r.Y
	if bar.Scrolls() {
		pnt.Scrollbar(bar, ui.ScrollbarState{Dragging: p.bar.Active})
	}
}

func (p *hexPane) drawText(pnt *ui.Painter, text string, x, y float32, color style.Color) {
	sh := p.shape(text)
	sh.draw(pnt, x, y+(p.lineH-sh.h)/2, color)
}

func rowSelection(start, end, selA, selB int64) (first, last int, ok bool) {
	from, to := max(selA, start), min(selB, end)
	return int(from - start), int(to - start - 1), from < to
}

func (p *hexPane) paintSelection(pnt *ui.Painter, color style.Color, first, last int, pos hexRowPos) {
	hexStart := pos.hexX + float32(hexdump.HexColumn(first))*p.charW
	hexEnd := pos.hexX + float32(hexdump.HexColumn(last)+2)*p.charW
	pnt.Fill(ui.Rect{X: hexStart, Y: pos.y, W: hexEnd - hexStart, H: p.lineH}, color, 0)
	pnt.Fill(ui.Rect{X: pos.asciiX + float32(first)*p.charW, Y: pos.y, W: float32(last-first+1) * p.charW, H: p.lineH}, color, 0)
}

func (p *hexPane) scrollbar() ui.Scrollbar {
	return ui.Scrollbar{
		Box: ui.Rect{W: p.viewW, H: p.viewH}, Style: p.barStyle,
		View: float32(p.fullRows()), Content: float32(hexdump.Rows(p.size.Peek())), Offset: float32(p.cur.Peek().top),
	}
}

func (p *hexPane) maxTop() int64 { return max(hexdump.Rows(p.size.Peek())-int64(p.fullRows()), 0) }

func (p *hexPane) clamp(c hexCursor) hexCursor {
	c.top = min(max(c.top, 0), p.maxTop())
	return c
}

func (p *hexPane) setTop(top int64) {
	c := p.cur.Peek()
	c.top = top
	p.cur.Set(p.clamp(c))
}

func (p *hexPane) scrollRows(n int64) { p.setTop(p.cur.Peek().top + n) }

func (p *hexPane) scroll(ev ui.ScrollEvent) bool {
	p.wheelY += ev.DY
	if n := int64(p.wheelY / p.lineH); n != 0 {
		p.scrollRows(n)
		p.wheelY -= float32(n) * p.lineH
	}
	return true
}

func (p *hexPane) pointer(ev ui.PointerEvent) {
	switch ev.Kind {
	case ui.PointerPress:
		p.pointerDown(ev)
	case ui.PointerMove:
		p.pointerMove(ev)
	default:
		if p.bar.Active {
			p.dumpEl.Repaint()
		}
		p.dragging, p.bar.Active = false, false
	}
}

func (p *hexPane) selectAll() {
	size := p.size.Peek()
	c := p.cur.Peek()
	c.anchor, c.caret, c.hasSel = 0, size-1, size > 0
	p.cur.Set(c)
}

func (p *hexPane) key(ev ui.KeyEvent) bool {
	extend := ev.Mods&ui.Shift != 0
	switch ev.Mods &^ ui.Shift {
	case 0:
		return p.plainKey(ev.Key, extend)
	case ui.Cmd:
		switch ev.Key {
		case ui.KeyA:
			p.selectAll()
		case ui.KeyC:
			p.copySelection(!extend)
		case ui.KeyG:
			p.focusGoTo()
		case ui.KeyUp, ui.KeyHome:
			p.moveTo(0, extend)
		case ui.KeyDown, ui.KeyEnd:
			p.moveTo(p.size.Peek()-1, extend)
		default:
			return false
		}
		return true
	}
	return false
}

func (p *hexPane) focusGoTo() {
	if p.goField == nil {
		return
	}
	p.goField.Focus()
	p.goField.SetTextSelection(0, utf8.RuneCountInString(p.goTo.Peek()))
}

func (p *hexPane) plainKey(key ui.Key, extend bool) bool {
	page := int64(max(p.fullRows()-1, 1)) * hexdump.BytesPerRow
	caret := p.cur.Peek().caret
	switch key {
	case ui.KeyLeft:
		p.moveBy(-1, extend)
	case ui.KeyRight:
		p.moveBy(1, extend)
	case ui.KeyUp:
		p.moveBy(-hexdump.BytesPerRow, extend)
	case ui.KeyDown:
		p.moveBy(hexdump.BytesPerRow, extend)
	case ui.KeyPageUp:
		p.moveBy(-page, extend)
	case ui.KeyPageDown:
		p.moveBy(page, extend)
	case ui.KeyHome:
		p.moveTo(caret/hexdump.BytesPerRow*hexdump.BytesPerRow, extend)
	case ui.KeyEnd:
		p.moveTo(caret/hexdump.BytesPerRow*hexdump.BytesPerRow+hexdump.BytesPerRow-1, extend)
	case ui.KeyEscape:
		c := p.cur.Peek()
		held := c.hasSel
		c.hasSel = false
		p.cur.Set(c)
		return held
	default:
		return false
	}
	return true
}

func (p *hexPane) moveBy(delta int64, extend bool) {
	c := p.cur.Peek()
	if !c.hasSel {
		p.moveTo(c.top*hexdump.BytesPerRow, false)
		return
	}
	p.moveTo(c.caret+delta, extend)
}

func (p *hexPane) moveTo(off int64, extend bool) {
	size := p.size.Peek()
	if size == 0 {
		return
	}
	off = min(max(off, 0), size-1)
	c := p.cur.Peek()
	c.caret = off
	if !extend || !c.hasSel {
		c.anchor = off
	}
	c.hasSel = true
	p.cur.Set(p.reveal(c, off))
}

func (p *hexPane) reveal(c hexCursor, off int64) hexCursor {
	row := hexdump.RowOf(off)
	switch {
	case row < c.top:
		c.top = row
	case row >= c.top+int64(p.fullRows()):
		c.top = row - int64(p.fullRows()) + 1
	}
	return p.clamp(c)
}

func (p *hexPane) pointerDown(ev ui.PointerEvent) {
	if ev.Button != pointerPrimary {
		return
	}
	p.s.focus.Focus()
	if ev.X >= p.viewW-p.barStyle.TrackWidth {
		if bar := p.scrollbar(); bar.Scrolls() {
			if offset, jumped := p.bar.Press(bar, ev.Y); jumped {
				p.scrollToBar(offset)
			}
			p.dumpEl.Repaint()
			return
		}
	}
	off, ok := p.byteAt(ev.X, ev.Y)
	if !ok {
		return
	}
	c := p.cur.Peek()
	c.caret = off
	if ev.Mods&ui.Shift == 0 || !c.hasSel {
		c.anchor = off
	}
	c.hasSel = true
	p.cur.Set(c)
	p.dragging = true
}

func (p *hexPane) pointerMove(ev ui.PointerEvent) {
	switch {
	case p.bar.Active:
		p.scrollToBar(p.bar.Offset(p.scrollbar(), ev.Y))
	case p.dragging && ev.Button == pointerPrimary:
		if off, ok := p.byteAt(ev.X, ev.Y); ok {
			c := p.cur.Peek()
			c.caret = off
			p.cur.Set(c)
		}
	}
}

func (p *hexPane) scrollToBar(offset float32) { p.setTop(int64(offset)) }

func (p *hexPane) byteAt(x, y float32) (int64, bool) {
	size := p.size.Peek()
	if p.charW == 0 || size == 0 {
		return 0, false
	}
	row := min(max(p.cur.Peek().top+int64(math.Floor(float64(y/p.lineH))), 0), hexdump.Rows(size)-1)
	col := int(math.Floor(float64((x - hexPadX) / p.charW)))
	hit, ok := p.layout.Hit(col)
	if !ok {
		return 0, false
	}
	return min(row*hexdump.BytesPerRow+int64(hit.Index), size-1), true
}

func (p *hexPane) copySelection(asHex bool) {
	start, end, ok := selectedRange(p.cur.Peek(), p.size.Peek())
	if !ok || p.file == nil {
		return
	}
	if end-start > hexCopyLimit {
		p.s.h.Notify(fmt.Sprintf("Selection is larger than %d MB and was not copied", hexCopyLimit>>20))
		return
	}
	c := ui.Current()
	file, gen := p.file, p.gen
	applog.Go(func() {
		data, err := hexdump.ReadRange(file, start, end)
		p.s.publish(func() {
			if gen != p.gen {
				return
			}
			if err != nil {
				p.s.h.ShowError("Cannot copy the bytes", err)
				return
			}
			text, kind := hexdump.HexString(data), "hex"
			if !asHex {
				text, kind = hexdump.FormatASCII(data), "text"
			}
			c.WriteClipboard(text)
			p.s.h.Notify(fmt.Sprintf("Copied %s bytes as %s", formatCount(end-start), kind))
		})
	})
}
