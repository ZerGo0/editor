Title: bug: ui/editor takes ~35 frames to measure wraps after a SoftWrap toggle on a long text

> [!NOTE]
> This issue was AI assisted. Facts have been checked and validated by hand.

Hey, after updating to 1.0, turning on word wrap in a big file got a lot slower. With 100,000 lines of 160 characters, `st.SoftWrap = true; st.Refresh()` keeps the editor drawing for about 0.5 s (1 s or more when the machine is busy). On 0.10 it took 34 ms.

From what I can tell, `Place` measures the wraps of every line with a 4 ms budget per frame (`ui/editor/mount.go:253`, `view.go:1576`), so it takes ~35 frames for ~140 ms of actual work. Lines far from the view could probably be estimated (`LineTop` already says they may be), or measured with a bigger budget when no input is pending, like `ContentSize` does.

Repro:

```go
package wraprepro

import (
	"strings"
	"testing"
	"time"

	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

func TestWrapToggle(t *testing.T) {
	st := &editor.State{Buffer: editor.NewBuffer(strings.Repeat(strings.Repeat("word ", 32)+"\n", 100_000))}
	tt := ui.NewTester(func() { editor.View(st) }, 1200, 800)
	tt.Frame()
	st.SoftWrap = true
	st.Refresh()
	start, frames := time.Now(), 0
	for frames == 0 || tt.FrameRequested() {
		tt.Frame()
		frames++
	}
	t.Logf("%d frames, %v", frames, time.Since(start).Round(time.Millisecond))
}
```

Output:

```
=== RUN   TestWrapToggle
    wrap_test.go:23: 35 frames, 143ms
--- PASS: TestWrapToggle (0.21s)
```

Version: `github.com/egoist/mygo v1.0.0-beta.8`, Go 1.27.4, macOS.
