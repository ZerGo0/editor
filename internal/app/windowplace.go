package app

import (
	"encoding/json"
	"errors"
	"io/fs"
	"log"
	"os"
	"path/filepath"

	"github.com/egoist/mygo"
)

const (
	windowStateFile    = "window-state.json"
	projectStatePrefix = "project:"
)

func projectStateKey(root string) string { return projectStatePrefix + root }

func (a *App) placeProjectWindow(o *mygo.WindowOptions) {
	st, ok := a.lastWindowState()
	if !ok {
		return
	}
	o.Width, o.Height, o.Maximized = st.Width, st.Height, st.Maximized
	if onDisplay(mygo.Rectangle{X: st.X, Y: st.Y, Width: st.Width, Height: st.Height}) {
		o.X, o.Y = st.X, st.Y
	}
}

func (a *App) lastWindowState() (mygo.WindowState, bool) {
	if pw := a.lastActiveWindow(); pw != nil && !pw.win.IsFullScreen() {
		b := pw.win.Bounds()
		return mygo.WindowState{X: b.X, Y: b.Y, Width: b.Width, Height: b.Height, Maximized: pw.win.IsMaximized()}, true
	}
	states := savedWindowStates()
	for _, root := range a.store.State.Recent {
		if st, ok := states[projectStateKey(root)]; ok && st.Width > 0 && st.Height > 0 {
			return st, true
		}
	}
	return mygo.WindowState{}, false
}

func savedWindowStates() map[string]mygo.WindowState {
	dir, err := mygo.App.Path(mygo.PathUserData)
	if err != nil {
		log.Printf("read window states: %v", err)
		return nil
	}
	data, err := os.ReadFile(filepath.Join(dir, windowStateFile))
	if errors.Is(err, fs.ErrNotExist) {
		return nil
	}
	var states map[string]mygo.WindowState
	if err == nil {
		err = json.Unmarshal(data, &states)
	}
	if err != nil {
		log.Printf("read window states: %v", err)
	}
	return states
}

func onDisplay(r mygo.Rectangle) bool {
	area := mygo.Screen.DisplayMatching(r).WorkArea
	return min(area.X+area.Width, r.X+r.Width) > max(area.X, r.X) && min(area.Y+area.Height, r.Y+r.Height) > max(area.Y, r.Y)
}
