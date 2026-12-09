package desktop

import (
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
)

var osCall = regexp.MustCompile(`\bmygo\.(Dialog|Shell|Clipboard)\.|\bmygo\.App\.(AddRecentDocument|ClearRecentDocuments)\b`)

func TestOnlyDesktopCallsTheOS(t *testing.T) {
	t.Parallel()
	root := filepath.Join("..", "..")
	own, err := filepath.Abs(".")
	if err != nil {
		t.Fatal(err)
	}
	err = filepath.WalkDir(root, func(path string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if d.IsDir() {
			abs, err := filepath.Abs(path)
			if err != nil {
				return err
			}
			if path != root && strings.HasPrefix(d.Name(), ".") || abs == own {
				return filepath.SkipDir
			}
			return nil
		}
		if filepath.Ext(path) != ".go" {
			return nil
		}
		data, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		for i, line := range strings.Split(string(data), "\n") {
			if osCall.MatchString(line) {
				t.Errorf("%s:%d calls the OS through mygo: call internal/desktop, so headless builds never reach the user's desktop", path, i+1)
			}
		}
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
}
