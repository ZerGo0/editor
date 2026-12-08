package viewer

import (
	"errors"
	"testing"
	"time"

	"github.com/egoist/mygo/ui"
)

type fakePlayer struct {
	playing *ui.Signal[bool]
	pos     *ui.Signal[time.Duration]
	dur     *ui.Signal[time.Duration]
	ready   *ui.Signal[bool]
	err     *ui.Signal[error]
	volume  float64
	loop    bool
	closed  bool
	seeks   []time.Duration
}

func newFakePlayer() *fakePlayer {
	return &fakePlayer{
		playing: ui.NewSignal(false), pos: ui.NewSignal[time.Duration](0), dur: ui.NewSignal(90 * time.Second),
		ready: ui.NewSignal(true), err: ui.NewSignal[error](nil), volume: 1,
	}
}

func (f *fakePlayer) Play()                   { f.playing.Set(true) }
func (f *fakePlayer) Pause()                  { f.playing.Set(false) }
func (f *fakePlayer) Playing() bool           { return f.playing.Get() }
func (f *fakePlayer) Position() time.Duration { return f.pos.Get() }
func (f *fakePlayer) Duration() time.Duration { return f.dur.Get() }
func (f *fakePlayer) Seek(d time.Duration)    { f.pos.Set(d); f.seeks = append(f.seeks, d) }
func (f *fakePlayer) Ready() bool             { return f.ready.Get() }
func (f *fakePlayer) Err() error              { return f.err.Get() }
func (f *fakePlayer) SetVolume(v float64)     { f.volume = v }
func (f *fakePlayer) SetLoop(loop bool)       { f.loop = loop }
func (f *fakePlayer) Close()                  { f.closed = true }
func (f *fakePlayer) show() ui.Element        { return ui.Box() }

type mediaFixture struct {
	s     *State
	p     *mediaPane
	h     *fakeHost
	tt    *ui.Tester
	opens int
	fake  *fakePlayer
}

func openMedia(t *testing.T, name string, kind Kind) *mediaFixture {
	t.Helper()
	fx := newMediaFixture(t, name, kind)
	fx.tt = viewTester(fx.s)
	return fx
}

func newMediaFixture(t *testing.T, name string, kind Kind) *mediaFixture {
	t.Helper()
	fx := &mediaFixture{h: newFakeHost(), fake: newFakePlayer()}
	path := writeFile(t, t.TempDir(), name, []byte("media bytes"))
	fx.s = newState(fx.h, path, kind, Options{})
	fx.p = newMediaPane(fx.s, func(string) (mediaPlayer, error) {
		fx.opens++
		return fx.fake, nil
	})
	fx.s.pane = fx.p
	t.Cleanup(fx.s.Close)
	return fx
}

func TestMediaPlayPauseAndTime(t *testing.T) {
	fx := openMedia(t, "clip.mp4", Video)
	if !fx.tt.HasText("0:00 / 1:30") || !hasControl(fx.tt, "Play") {
		t.Fatalf("texts: %q", fx.tt.Texts())
	}
	if err := fx.tt.Click("Play"); err != nil {
		t.Fatal(err)
	}
	if !fx.fake.playing.Peek() || !hasControl(fx.tt, "Pause") {
		t.Fatalf("after Play: playing %v texts %q", fx.fake.playing.Peek(), fx.tt.Texts())
	}
	if err := fx.tt.Click("Pause"); err != nil {
		t.Fatal(err)
	}
	if fx.fake.playing.Peek() {
		t.Error("Pause did not pause")
	}
}

func TestMediaSpaceTogglesPlayback(t *testing.T) {
	fx := openMedia(t, "clip.mp4", Video)
	fx.s.Focus()
	fx.tt.Frame()
	fx.tt.Key(0, ui.KeySpace)
	if !fx.fake.playing.Peek() {
		t.Fatal("Space did not play")
	}
	fx.tt.Key(0, ui.KeySpace)
	if fx.fake.playing.Peek() {
		t.Fatal("Space did not pause")
	}
}

func TestMediaVolumeLoopAndSeekControlsExist(t *testing.T) {
	fx := openMedia(t, "clip.mp4", Video)
	for _, label := range []string{"Seek", "Volume", "Loop"} {
		if _, ok := fx.tt.AccessNamed(label); !ok {
			t.Errorf("no %q control", label)
		}
	}
	if err := fx.tt.Click("Loop"); err != nil {
		t.Fatal(err)
	}
	if !fx.fake.loop {
		t.Error("the Loop toggle did not loop a video")
	}
}

func TestMediaShowsLoadingUntilDurationIsKnown(t *testing.T) {
	fx := openMedia(t, "song.mp3", Audio)
	fx.fake.ready.Set(false)
	fx.fake.dur.Set(0)
	fx.tt.Frame()
	if a, ok := fx.tt.AccessNamed("Play"); !ok || !a.Disabled {
		t.Errorf("Play while loading: %+v %v", a, ok)
	}
	if _, ok := fx.tt.AccessNamed(spinnerOverlayLabel); !ok {
		t.Error("no spinner while loading")
	}
}

func TestAudioLoopsAndStopsAtTheEnd(t *testing.T) {
	fx := openMedia(t, "song.mp3", Audio)
	fx.fake.pos.Set(fx.fake.dur.Peek())
	fx.fake.playing.Set(true)
	fx.tt.Frame()
	if fx.fake.playing.Peek() || fx.fake.pos.Peek() != 0 {
		t.Errorf("audio at the end: playing %v pos %v", fx.fake.playing.Peek(), fx.fake.pos.Peek())
	}
	fx.p.loop.Set(true)
	fx.fake.pos.Set(fx.fake.dur.Peek())
	fx.fake.playing.Set(true)
	fx.tt.Frame()
	if !fx.fake.playing.Peek() || fx.fake.pos.Peek() != 0 {
		t.Errorf("looping audio at the end: playing %v pos %v", fx.fake.playing.Peek(), fx.fake.pos.Peek())
	}
	fx.fake.pos.Set(5 * time.Second)
	fx.tt.Advance(audioTick)
	if !fx.tt.HasText("0:05 / 1:30") {
		t.Errorf("the clock did not move without input: %q", fx.tt.Texts())
	}
}

func TestMediaIdleAsksForNoFrames(t *testing.T) {
	fx := openMedia(t, "song.mp3", Audio)
	if fx.tt.FrameRequested() {
		t.Error("paused audio keeps asking for frames")
	}
}

func TestMediaErrorOffersRetry(t *testing.T) {
	fx := openMedia(t, "clip.mkv", Video)
	fx.fake.err.Set(errors.New("unsupported codec"))
	fx.tt.Frame()
	if !fx.tt.HasText("Cannot play this file") || !fx.tt.HasText("unsupported codec") {
		t.Fatalf("texts: %q", fx.tt.Texts())
	}
	fx.p.open = func(string) (mediaPlayer, error) {
		fx.opens++
		fx.fake.err.Set(nil)
		return fx.fake, nil
	}
	if err := fx.tt.Click("Retry"); err != nil {
		t.Fatal(err)
	}
	if fx.opens != 2 || !hasControl(fx.tt, "Play") {
		t.Errorf("opens %d texts %q", fx.opens, fx.tt.Texts())
	}
}

func TestMediaOpenFailureIsShown(t *testing.T) {
	fx := openMedia(t, "clip.mp4", Video)
	fx.p.open = func(string) (mediaPlayer, error) { return nil, errors.New("no media framework") }
	fx.s.Reload()
	fx.tt.Frame()
	if !fx.tt.HasText("no media framework") || !fx.fake.closed {
		t.Errorf("texts %q closed %v", fx.tt.Texts(), fx.fake.closed)
	}
}

func TestMediaPausesWhenTheViewIsNoLongerShown(t *testing.T) {
	fx := newMediaFixture(t, "song.mp3", Audio)
	shown := ui.NewSignal(true)
	tt := ui.NewTester(func() { ui.Show(shown, func() { fx.s.View() }) }, testWidth, testHeight)
	fx.p.toggle()
	tt.Frame()
	if !fx.fake.playing.Peek() {
		t.Fatal("toggle did not play")
	}
	shown.Set(false)
	tt.Frame()
	if fx.fake.playing.Peek() || fx.p.stopTick != nil {
		t.Errorf("playing %v ticking %v", fx.fake.playing.Peek(), fx.p.stopTick != nil)
	}
}

func TestMediaKeepsPlayingWhileShown(t *testing.T) {
	fx := openMedia(t, "song.mp3", Audio)
	fx.p.toggle()
	for range 4 {
		fx.tt.Advance(audioTick)
	}
	if !fx.fake.playing.Peek() {
		t.Error("the player paused while its view is shown")
	}
}

func TestMediaPauseAndClose(t *testing.T) {
	fx := openMedia(t, "song.mp3", Audio)
	fx.p.toggle()
	fx.tt.Frame()
	fx.s.Pause()
	if fx.fake.playing.Peek() || fx.p.stopTick != nil {
		t.Error("Pause left the player running")
	}
	fx.s.Close()
	if !fx.fake.closed {
		t.Error("Close did not close the player")
	}
}

func TestMediaInfoLine(t *testing.T) {
	fx := openMedia(t, "clip.mp4", Video)
	if got := fx.p.info(); got != "1:30  \u00b7  11 bytes" {
		t.Errorf("info = %q", got)
	}
}
