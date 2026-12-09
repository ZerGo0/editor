package desktop

import "github.com/egoist/mygo"

func WriteText(text string) {
	if headless == nil {
		mygo.Clipboard.WriteText(text)
		return
	}
	clipMu.Lock()
	defer clipMu.Unlock()
	clipboard = text
}

func ReadText() string {
	if headless == nil {
		return mygo.Clipboard.ReadText()
	}
	clipMu.Lock()
	defer clipMu.Unlock()
	return clipboard
}
