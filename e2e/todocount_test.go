//go:build e2e

package e2e

import (
	"fmt"
	"testing"
)

const todoCountFiles = 300

func TestTODOCountShowsEveryCommentOnceTheScanEnds(t *testing.T) {
	t.Parallel()
	files := map[string]string{}
	for i := range todoCountFiles {
		files[fmt.Sprintf("src/f%03d.go", i)] = fmt.Sprintf("package src\n\n// TODO: item %d\n", i)
	}
	app, win, _ := openProject(t, files)
	app.WaitNode(win, "every TODO counted", Label(fmt.Sprintf("%d TODO comments", todoCountFiles)))
}
