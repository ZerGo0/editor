package viewer

import (
	"fmt"
	"os"
	"time"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/video"
)

const (
	audioTick           = 250 * time.Millisecond
	audioEndSlack       = 150 * time.Millisecond
	spinnerOverlayLabel = "Loading media"
	mediaLabel          = "Media player"
	volumeMax           = 1
	minSeekSeconds      = 1
)

var (
	mediaShape     = style.Of(style.Grow(1), style.Width(style.Fill))
	stageShape     = style.Of(style.Grow(1), style.Width(style.Fill), style.Align(style.Center), style.Justify(style.Center), style.Gap(token.GapRowIcon.Px()))
	hiddenSurface  = style.Of(style.Width(0), style.Height(0))
	transportShape = style.Of(style.Gap(token.GapControl.Px()), style.Align(style.Center), style.Height(token.ToolbarHeight.Px()), style.Padding(0, token.PadRow.Px()),
		style.NoShrink(true), style.Width(style.Fill), style.BorderWidth(token.BorderWidth.Px(), 0, 0, 0))
	clockShape  = style.Of(style.Width(token.ClockWidth.Px()), style.SingleLine(true))
	volumeIcon  = style.Of(style.Width(token.IconSize.Px()), style.Height(token.IconSize.Px()), style.NoShrink(true))
	volumeShape = style.Width(token.SliderWidth.Px())
)

// TECHDEBT: Audio-only files ride AVFoundation, which never reports their end, so the pane polls the clock every audioTick; move to package audio once the go-mp3, oggvorbis and flac modules are in go.mod.
type mediaPlayer interface {
	Play()
	Pause()
	Playing() bool
	Position() time.Duration
	Duration() time.Duration
	Seek(time.Duration)
	Ready() bool
	Err() error
	SetVolume(float64)
	SetLoop(bool)
	Close()
	show() ui.Element
}

type systemPlayer struct{ *ui.VideoPlayer }

func (p systemPlayer) Playing() bool { return p.IsPlaying() }

func (p systemPlayer) SetVolume(v float64) { p.VideoPlayer.SetVolume(v) }

func (p systemPlayer) SetLoop(loop bool) { p.VideoPlayer.SetLoop(loop) }

func (p systemPlayer) show() ui.Element {
	return ui.Video(p.VideoPlayer).Fit(ui.Contain).Key("video")
}

func openSystemPlayer(path string) (mediaPlayer, error) {
	vp, err := video.Open(path)
	if err != nil {
		return nil, fmt.Errorf("open media: %w", err)
	}
	vp.Pause()
	return systemPlayer{vp}, nil
}

type mediaView struct {
	player mediaPlayer
	err    error
}

type mediaPane struct {
	s        *State
	audio    bool
	open     func(path string) (mediaPlayer, error)
	player   *ui.Signal[mediaPlayer]
	err      *ui.Signal[error]
	volume   *ui.Signal[float64]
	loop     *ui.Signal[bool]
	pos      *ui.Signal[float64]
	tick     *ui.Signal[uint64]
	size     int64
	stopTick func()
}

func newMediaPane(s *State, open func(path string) (mediaPlayer, error)) *mediaPane {
	p := &mediaPane{
		s: s, audio: s.kind == Audio, open: open,
		player: ui.NewSignal[mediaPlayer](nil),
		err:    ui.NewSignal[error](nil),
		volume: ui.NewSignal[float64](volumeMax),
		loop:   ui.NewSignal(false),
		pos:    ui.NewSignal[float64](0),
		tick:   ui.NewSignal[uint64](0),
	}
	p.start()
	return p
}

func (p *mediaPane) start() {
	p.cancelTick()
	p.closePlayer()
	p.err.Set(nil)
	info, err := os.Stat(p.s.path)
	if err != nil {
		p.err.Set(err)
		return
	}
	p.size = info.Size()
	player, err := p.open(p.s.path)
	if err != nil {
		p.err.Set(err)
		return
	}
	player.SetVolume(p.volume.Peek())
	player.SetLoop(p.loop.Peek() && !p.audio)
	p.player.Set(player)
}

func (p *mediaPane) closePlayer() {
	if pl := p.player.Peek(); pl != nil {
		pl.Close()
		p.player.Set(nil)
	}
}

func (p *mediaPane) reload() { p.start() }

func (p *mediaPane) pause() {
	if pl := p.player.Peek(); pl != nil && pl.Playing() {
		pl.Pause()
	}
	p.cancelTick()
}

func (p *mediaPane) close() {
	p.cancelTick()
	p.closePlayer()
}

func (p *mediaPane) cancelTick() {
	if p.stopTick != nil {
		p.stopTick()
		p.stopTick = nil
	}
}

func (p *mediaPane) toggle() {
	pl := p.player.Peek()
	if pl == nil {
		return
	}
	if pl.Playing() {
		pl.Pause()
		return
	}
	pl.Play()
}

func (p *mediaPane) current() mediaView {
	if err := p.err.Get(); err != nil {
		return mediaView{err: err}
	}
	pl := p.player.Get()
	if pl != nil {
		if err := pl.Err(); err != nil {
			return mediaView{err: err}
		}
	}
	return mediaView{player: pl}
}

func (p *mediaPane) info() string {
	pl := p.player.Get()
	if pl == nil {
		return ""
	}
	dur := ""
	if d := pl.Duration(); d > 0 {
		dur = formatClock(d)
	}
	return joinInfo(dur, formatSize(p.size))
}

func (p *mediaPane) controls() {}

func mediaLoaded(pl mediaPlayer) bool { return pl.Ready() || pl.Duration() > 0 }

func (p *mediaPane) body() {
	c := ui.Current()
	ui.OnCleanup(p.pause)
	ui.DynamicOn(p.current, func(v mediaView) {
		if v.err != nil {
			p.cancelTick()
			detail.Failed("Cannot play this file", v.err, p.start)
			return
		}
		pl := v.player
		if pl == nil {
			return
		}
		ui.OnCleanup(p.cancelTick)
		if p.audio {
			ui.Watch(pl.Playing, func(on, _ bool) {
				if on {
					p.advance(c, pl)
					return
				}
				p.cancelTick()
			})
		}
		col := ui.Column().Key("media").Style(mediaShape).Focusable().FocusRing(false).Role(ui.RoleGroup).Label(mediaLabel)
		p.s.focusable(col)
		col.OnShortcut(0, ui.KeySpace, p.toggle).Children(func() {
			p.stage(pl)
			p.transport(pl)
		})
	})
}

func (p *mediaPane) advance(c *ui.Context, pl mediaPlayer) {
	p.cancelTick()
	if !pl.Playing() {
		return
	}
	if dur := pl.Duration(); dur > 0 && pl.Position() >= dur-audioEndSlack {
		pl.Seek(0)
		if !p.loop.Peek() {
			pl.Pause()
			return
		}
	}
	p.tick.Set(p.tick.Peek() + 1)
	p.stopTick = c.After(audioTick, func() { p.advance(c, pl) })
}

func (p *mediaPane) stage(pl mediaPlayer) {
	pal := token.Of()
	ui.Column().Key("stage").Style(stageShape, style.Background(pal.Layer.Editor)).Children(func() {
		surface := pl.show()
		if p.audio {
			surface.Style(hiddenSurface).AccessHidden(true).IgnoreInput(true)
			design.Text(p.s.name(), token.TextStrong)
			design.Text(p.s.kind.String(), token.TextLabel)
		} else {
			surface.Style(mediaShape)
		}
		ui.Show(func() bool { return !mediaLoaded(pl) }, func() {
			feedback.Spinner(spinnerOverlayLabel).Style(overlayShape)
		})
	})
}

func (p *mediaPane) position(pl mediaPlayer) time.Duration {
	p.tick.Get()
	return pl.Position()
}

func (p *mediaPane) transport(pl mediaPlayer) {
	pal := token.Of()
	ui.Row().Key("transport").Style(transportShape, style.Background(pal.Layer.Panel), style.BorderColor(pal.Border.Default)).Role(ui.RoleToolbar).Label("Media controls").Children(func() {
		playButton("play", pl.Playing, func() bool { return !mediaLoaded(pl) }, p.toggle)
		design.Text(func() string { return formatClock(p.position(pl)) + " / " + formatClock(pl.Duration()) }, token.TextLabel).Key("time").Style(clockShape)
		ui.Watch(func() float64 { return p.position(pl).Seconds() }, func(v, _ float64) { p.pos.Set(v) })
		ui.DynamicOn(pl.Duration, func(dur time.Duration) {
			ui.Slider(p.pos, 0, max(dur.Seconds(), minSeekSeconds)).Key("seek").Label("Seek").Style(style.Grow(1)).
				Disabled(func() bool { return !mediaLoaded(pl) || dur <= 0 }).
				OnChange(func() { pl.Seek(time.Duration(p.pos.Peek() * float64(time.Second))) })
		})
		ui.Icon(icons.Volume).Style(volumeIcon, style.TextColor(pal.Icon)).AccessHidden(true)
		ui.Slider(p.volume, 0, volumeMax).Key("volume").Label("Volume").Style(volumeShape).OnChange(func() { pl.SetVolume(p.volume.Peek()) })
		action.Checkbox("Loop", p.loop, action.ChoiceOptions{ID: "loop"}).OnChange(func() { pl.SetLoop(p.loop.Peek() && !p.audio) })
	})
}
