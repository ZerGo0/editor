//go:build e2e

package e2e

import (
	"sync"

	"github.com/ZerGo0/editor/e2e/qa"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var measureMu sync.Mutex

func uiTextMeasurer() qa.TextMeasurer {
	return func(texts []string, size float64) []float64 {
		measureMu.Lock()
		defer measureMu.Unlock()
		widths := make([]float64, len(texts))
		for i, text := range texts {
			widths[i] = float64(ui.ShapeText(text, style.FontSize(float32(size)), 0).Width)
		}
		return widths
	}
}
