package desktop

import (
	"fmt"
	"log"
	"os"
	"path/filepath"
	"time"

	"github.com/egoist/mygo"
)

const trashDirPerm = 0o700

func OpenExternal(url string) error {
	if headless == nil {
		return mygo.Shell.OpenExternal(url)
	}
	log.Printf("open external: %q: skipped", url)
	return nil
}

func ShowItemInFolder(path string) {
	if headless == nil {
		mygo.Shell.ShowItemInFolder(path)
		return
	}
	log.Printf("show in folder: %q: skipped", path)
}

func TrashItem(path string) error {
	_, err := TrashItemResult(path)
	return err
}

func TrashItemResult(path string) (string, error) {
	if headless == nil {
		return mygo.Shell.TrashItemResult(path)
	}
	if err := os.MkdirAll(headless.TrashDir, trashDirPerm); err != nil {
		return "", err
	}
	dest := filepath.Join(headless.TrashDir, fmt.Sprintf("%d-%s", time.Now().UnixNano(), filepath.Base(path)))
	if err := os.Rename(path, dest); err != nil {
		return "", err
	}
	return dest, nil
}
