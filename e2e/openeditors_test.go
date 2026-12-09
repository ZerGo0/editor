//go:build e2e

package e2e

import (
	"fmt"
	"strings"
	"testing"
)

func TestOpenEditorsRowsHaveAReadableKey(t *testing.T) {
	t.Parallel()
	app, win, _ := openProject(t, map[string]string{"a.txt": "alpha\n"})
	openInEditor(t, app, win, "a.txt")
	app.Click(win, app.WaitNode(win, "Open Editors header", RoleLabel("disclosure", "Open Editors")), 1)
	row := app.WaitNode(win, "a.txt open editor", func(n Node) bool { return n.Role == "listItem" && strings.HasPrefix(n.Label, "a.txt") })
	if key := fmt.Sprint(row.Key); strings.ContainsAny(key, "&{}") || strings.Contains(key, "0x") {
		t.Fatalf("open editor row key %q is a struct dump", key)
	}
}
