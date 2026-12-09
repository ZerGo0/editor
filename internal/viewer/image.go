package viewer

import (
	"errors"
	"fmt"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	backdropChecker = iota
	backdropPlain
	backdropInverse
)

const (
	checkerSize     = 10
	panStep         = 48
	imageViewLabel  = "Image viewer"
	svgPreviewLabel = "SVG preview"
	pointerPrimary  = 0
)

var (
	backdropLabels = []string{"Checker", "Plain", "Invert"}
	errEmptySource = errors.New("empty source")
	canvasShape    = style.Of(style.Grow(1), style.Width(style.Fill), style.Align(style.Center), style.Justify(style.Center), style.Overflow(style.Clip))
	zoomLabelShape = style.Of(style.Width(token.ValueLabelWidth.Px()), style.TextAlign(style.Center), style.SingleLine(true))
)

type imagePhase int

const (
	imageLoading imagePhase = iota
	imageShown
	imageTooLarge
	imageFailed
	imageEmpty
)

type dragState struct {
	active bool
	x, y   float32
}

type pictureKey struct {
	pic *decoded
	fit bool
}

type imagePane struct {
	s        *State
	kind     Kind
	limit    int64
	convert  converter
	source   func() ([]byte, error)
	label    string
	gen      uint64
	err      *ui.Signal[error]
	big      *ui.Signal[*tooLargeError]
	empty    *ui.Signal[bool]
	pic      *ui.Signal[*decoded]
	player   *ui.VideoPlayer
	size     int64
	zoom     *ui.Signal[zoomState]
	backdrop *ui.Signal[int]
	view     *ui.Signal[ui.Size]
	drag     dragState
	released bool
}

func newImagePane(s *State, kind Kind) *imagePane {
	p := newImageSurface(s, kind, imageViewLabel)
	p.source = func() ([]byte, error) { return readLimited(s.path, imageFileLimit) }
	p.load()
	return p
}

func newImageSurface(s *State, kind Kind, label string) *imagePane {
	return &imagePane{
		s: s, kind: kind, limit: imagePixelLimit, convert: sipsConvert, label: label,
		err:      ui.NewSignal[error](nil),
		big:      ui.NewSignal[*tooLargeError](nil),
		empty:    ui.NewSignal(false),
		pic:      ui.NewSignal[*decoded](nil),
		zoom:     ui.NewSignal(zoomState{fit: true, enlargeToFit: kind == SVG}),
		backdrop: ui.NewSignal(backdropChecker),
		view:     ui.NewSignal(ui.Size{}),
	}
}

func (p *imagePane) setText(text string) {
	p.source = func() ([]byte, error) { return []byte(text), nil }
	p.load()
}

func (p *imagePane) load() {
	p.gen++
	gen := p.gen
	source, kind, path, limit, convert := p.source, p.kind, p.s.path, p.limit, p.convert
	p.err.Set(nil)
	p.big.Set(nil)
	p.empty.Set(false)
	applog.Go(func() {
		res, size, err := decodeSource(source, kind, path, limit, convert)
		p.s.publish(func() { p.finish(gen, res, size, err) })
	})
}

func decodeSource(source func() ([]byte, error), kind Kind, path string, limit int64, convert converter) (*decoded, int64, error) {
	data, err := source()
	if err != nil {
		return nil, 0, err
	}
	if len(data) == 0 {
		return nil, 0, errEmptySource
	}
	var res *decoded
	if kind == SVG {
		res, err = decodeSVG(data)
	} else {
		res, err = decodeRaster(data, path, limit, convert)
	}
	return res, int64(len(data)), err
}

func (p *imagePane) finish(gen uint64, res *decoded, size int64, err error) {
	if gen != p.gen {
		return
	}
	var big *tooLargeError
	switch {
	case errors.Is(err, errEmptySource):
		p.empty.Set(true)
		p.dropPicture()
	case errors.As(err, &big):
		p.big.Set(big)
		p.dropPicture()
	case err != nil:
		p.err.Set(err)
		p.dropPicture()
	default:
		p.install(res, size)
	}
}

func (p *imagePane) install(res *decoded, size int64) {
	var player *ui.VideoPlayer
	if res.frames != nil {
		var err error
		if player, err = ui.NewVideoPlayer(res.frames); err != nil {
			p.err.Set(fmt.Errorf("play animation: %w", err))
			p.dropPicture()
			return
		}
		player.SetLoop(true)
	}
	if old := p.pic.Peek(); old == nil || old.width != res.width || old.height != res.height {
		p.zoom.Set(zoomState{fit: true, enlargeToFit: p.zoom.Peek().enlargeToFit})
	}
	p.dropPlayer()
	p.player, p.size, p.released = player, size, false
	p.pic.Set(res)
}

func (p *imagePane) dropPlayer() {
	if p.player != nil {
		p.player.Close()
		p.player = nil
	}
}

func (p *imagePane) dropPicture() {
	p.dropPlayer()
	p.pic.Set(nil)
}

func (p *imagePane) reload() { p.load() }

func (p *imagePane) pause() {
	if p.player != nil {
		p.player.Pause()
	}
}

func (p *imagePane) close() {
	p.gen++
	p.dropPicture()
}

func (p *imagePane) info() string {
	pic := p.pic.Get()
	if pic == nil {
		return ""
	}
	parts := []string{fmt.Sprintf("%d x %d px", pic.width, pic.height), formatSize(p.size), pic.format}
	if len(pic.unsupported) > 0 {
		parts = append(parts, "Not shown: "+strings.Join(pic.unsupported, ", "))
	}
	return joinInfo(parts...)
}

func (p *imagePane) phase() imagePhase {
	switch {
	case p.big.Get() != nil:
		return imageTooLarge
	case p.err.Get() != nil:
		return imageFailed
	case p.empty.Get():
		return imageEmpty
	case p.pic.Get() == nil:
		return imageLoading
	}
	return imageShown
}

func (p *imagePane) body() {
	ui.DynamicOn(p.phase, func(phase imagePhase) {
		switch phase {
		case imageTooLarge:
			message("This image is too large to show", p.big.Peek().Error(), "Open in Preview", p.s.openInPreview)
		case imageFailed:
			detail.Failed("Cannot show this image", p.err.Peek(), p.load)
		case imageEmpty:
			message("Nothing to preview", "Add SVG markup to the file to see it here.", "", nil)
		case imageLoading:
			detail.Loading("Loading image")
		default:
			p.canvas()
		}
	})
}

func (p *imagePane) controls() {
	ui.Show(func() bool { return p.pic.Get() != nil }, func() {
		action.IconButton(icons.ZoomOut, "Zoom Out", action.IconOptions{ID: "zoom-out", Keys: zoomOutKeys}).OnClick(func() { p.zoomStep(-1) })
		design.Text(func() string { return fmt.Sprintf("%d%%", percentLabel(p.effective())) }, token.TextLabel).Key("zoom-level").Style(zoomLabelShape)
		action.IconButton(icons.ZoomIn, "Zoom In", action.IconOptions{ID: "zoom-in", Keys: zoomInKeys}).OnClick(func() { p.zoomStep(1) })
		action.Button("Fit", action.ButtonOptions{Variant: action.Ghost, Small: true, Tooltip: "Fit to Window", ID: "fit"}).OnClick(p.fit)
		action.Button("1:1", action.ButtonOptions{Variant: action.Ghost, Small: true, Tooltip: "Actual Size", Keys: "⌘0", ID: "actual"}).Label("Actual Size").OnClick(func() { p.zoomTo(1) })
		action.Segmented("Image background", p.backdrop, backdropLabels, action.SegmentedOptions{})
		ui.Show(p.animated, func() {
			playButton("animation", p.animationPlaying, nil, p.toggleAnimation)
		})
	})
}

func (p *imagePane) animated() bool {
	pic := p.pic.Get()
	return pic != nil && pic.frames != nil
}

func (p *imagePane) animationPlaying() bool {
	p.pic.Get()
	return p.player != nil && p.player.IsPlaying()
}

func (p *imagePane) toggleAnimation() {
	switch {
	case p.player == nil:
	case p.player.Playing():
		p.player.Pause()
	default:
		p.player.Play()
	}
}

func (p *imagePane) fit() {
	p.zoom.Set(zoomState{fit: true, enlargeToFit: p.zoom.Peek().enlargeToFit})
}

func (p *imagePane) canvas() {
	pal := token.Of()
	c := ui.Current()
	box := ui.Column().Key("canvas").Style(canvasShape, style.When(p.pannable, style.Cursor(style.CursorGrab))).Focusable().FocusRing(false).
		Role(ui.RoleImage).Label(p.label)
	p.s.focusable(box)
	size := box.Size()
	ui.Watch(size.Get, func(v, _ ui.Size) { p.view.Set(v) })
	box.OnScroll(p.scroll).OnPinch(p.pinch).OnPointer(p.pointer).OnKey(p.key).
		Draw(func(pnt *ui.Painter, r ui.Rect) { p.paintBackdrop(c, pnt, r, pal) })
	ui.Effect(func() {
		p.backdrop.Get()
		p.pic.Get()
		box.Repaint()
	})
	box.Children(p.picture)
}

func (p *imagePane) picture() {
	ui.DynamicOn(func() pictureKey { return pictureKey{pic: p.pic.Get(), fit: p.zoom.Get().fit} }, func(k pictureKey) {
		if k.pic == nil {
			return
		}
		var img *ui.ImageElement
		switch {
		case p.player != nil:
			img = ui.Video(p.player)
		case k.pic.svg != nil:
			img = ui.Image(k.pic.svg)
		default:
			img = ui.Image(k.pic.bitmap)
		}
		if k.fit {
			fit := ui.ScaleDown
			if p.zoom.Peek().enlargeToFit {
				fit = ui.Contain
			}
			img.Fit(fit).Key("picture").Style(viewShape).Label(p.s.name())
			return
		}
		img.Fit(ui.FillBox).Key("picture").Style(
			style.Position(style.Absolute),
			style.Width(func() float32 { w, _ := p.scaledSize(); return w }),
			style.Height(func() float32 { _, h := p.scaledSize(); return h }),
			style.Left(func() float32 { x, _ := p.centeredOrigin(); return x }),
			style.Top(func() float32 { _, y := p.centeredOrigin(); return y }),
			style.X(func() float32 { return p.zoom.Get().panX }),
			style.Y(func() float32 { return p.zoom.Get().panY }),
		).Label(p.s.name())
	})
}

func (p *imagePane) paintBackdrop(c *ui.Context, pnt *ui.Painter, r ui.Rect, t *token.Palette) {
	if pic := p.pic.Peek(); pic != nil && pic.bitmap != nil && !p.released {
		p.released = true
		c.Post(pic.bitmap.ReleasePixels)
	}
	switch p.backdrop.Peek() {
	case backdropPlain:
		pnt.Fill(r, t.Layer.Editor, 0)
	case backdropInverse:
		pnt.Fill(r, t.Text.Primary, 0)
	default:
		pnt.Fill(r, t.Layer.Editor, 0)
		for row, y := 0, float32(0); y < r.H; row, y = row+1, y+checkerSize {
			for col, x := 0, float32(0); x < r.W; col, x = col+1, x+checkerSize {
				if (row+col)%2 == 1 {
					pnt.Fill(ui.Rect{X: r.X + x, Y: r.Y + y, W: min(checkerSize, r.W-x), H: min(checkerSize, r.H-y)}, t.List.Hover, 0)
				}
			}
		}
	}
}

func (p *imagePane) centeredOrigin() (float32, float32) {
	w, h := p.scaledSize()
	viewW, viewH := p.viewSize()
	return (viewW - w) / 2, (viewH - h) / 2
}

func (p *imagePane) viewSize() (float32, float32) {
	v := p.view.Get()
	return v.Width, v.Height
}

func (p *imagePane) effective() float32 {
	zoom, pic := p.zoom.Get(), p.pic.Get()
	if !zoom.fit {
		return zoom.scale
	}
	if pic == nil {
		return 1
	}
	viewW, viewH := p.viewSize()
	return fitScale(viewW, viewH, float32(pic.width), float32(pic.height), zoom.enlargeToFit)
}

func (p *imagePane) scaledSize() (float32, float32) {
	pic := p.pic.Get()
	if pic == nil {
		return 0, 0
	}
	s := p.effective()
	return float32(pic.width) * s, float32(pic.height) * s
}

func (p *imagePane) pannable() bool {
	if p.zoom.Get().fit {
		return false
	}
	w, h := p.scaledSize()
	viewW, viewH := p.viewSize()
	return w > viewW || h > viewH
}

func (p *imagePane) panBy(dx, dy float32) bool {
	if !p.pannable() {
		return false
	}
	w, h := p.scaledSize()
	viewW, viewH := p.viewSize()
	zoom := p.zoom.Peek()
	zoom.panX = clampPan(zoom.panX+dx, w, viewW)
	zoom.panY = clampPan(zoom.panY+dy, h, viewH)
	p.zoom.Set(zoom)
	return true
}

func (p *imagePane) zoomAt(factor, px, py float32) {
	cur := p.effective()
	next := clampScale(cur * factor)
	zoom := p.zoom.Peek()
	panX, panY := zoom.panX, zoom.panY
	if zoom.fit {
		panX, panY = 0, 0
	}
	viewW, viewH := p.viewSize()
	pic := p.pic.Peek()
	w, h := float32(pic.width)*next, float32(pic.height)*next
	zoom.fit = false
	zoom.scale = next
	zoom.panX = clampPan(zoomAround(panX, cur, next, px, viewW/2), w, viewW)
	zoom.panY = clampPan(zoomAround(panY, cur, next, py, viewH/2), h, viewH)
	p.zoom.Set(zoom)
}

func (p *imagePane) zoomTo(scale float32) {
	viewW, viewH := p.viewSize()
	p.zoomAt(scale/p.effective(), viewW/2, viewH/2)
}

func (p *imagePane) zoomStep(dir int) {
	p.zoomTo(stepStop(p.effective(), dir))
}

func (p *imagePane) scroll(ev ui.ScrollEvent) bool {
	if ev.Mods&ui.Cmd != 0 {
		p.zoomAt(wheelFactor(ev.DY), ev.X, ev.Y)
		return true
	}
	return p.panBy(-ev.DX, -ev.DY)
}

func (p *imagePane) pinch(ev ui.Pinch) { p.zoomAt(ev.Scale, ev.X, ev.Y) }

func (p *imagePane) pointer(ev ui.PointerEvent) {
	switch ev.Kind {
	case ui.PointerPress:
		p.s.focus.Focus()
		p.drag = dragState{active: p.pannable(), x: ev.X, y: ev.Y}
	case ui.PointerMove:
		if !p.drag.active {
			return
		}
		p.panBy(ev.X-p.drag.x, ev.Y-p.drag.y)
		p.drag.x, p.drag.y = ev.X, ev.Y
	default:
		p.drag.active = false
	}
}

func (p *imagePane) key(ev ui.KeyEvent) bool {
	if ev.Mods&^ui.Shift == ui.Cmd {
		switch ev.Key {
		case ui.KeyEqual:
			p.zoomStep(1)
		case ui.KeyMinus:
			p.zoomStep(-1)
		case ui.Key0:
			p.zoomTo(1)
		default:
			return false
		}
		return true
	}
	if ev.Mods != 0 {
		return false
	}
	switch ev.Key {
	case ui.KeyLeft:
		return p.panBy(panStep, 0)
	case ui.KeyRight:
		return p.panBy(-panStep, 0)
	case ui.KeyUp:
		return p.panBy(0, panStep)
	case ui.KeyDown:
		return p.panBy(0, -panStep)
	}
	return false
}
