package gitui

import (
	"context"
	"errors"
	"fmt"
	"log"
	"regexp"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/git"
)

const (
	cloneCommand          = "git.clone"
	cloneRecursiveCommand = "git.cloneRecursive"
	cloneTitle            = "Clone"
	cloneURLTitle         = "Clone from URL"
	cloneOpenMessage      = "Would you like to open the repository?"
	cloneOpenLabel        = "Open"
	cloneOpenNewLabel     = "Open in New Window"
)

var cloneCommandPrefix = regexp.MustCompile(`^git\s+clone\s+`)

type folderPicker interface {
	PickFolder(title string) (string, error)
}

func (g *Git) cloneRepository() {
	g.cloneFrom(false)
}

func (g *Git) cloneRecursively() {
	g.cloneFrom(true)
}

func (g *Git) cloneFrom(recursive bool) {
	picker, ok := g.h.(folderPicker)
	if !ok {
		g.h.Notify("Clone is not available in this window.")
		return
	}
	g.h.Ask(cloneURLTitle, cloneTitle, "", func(input string) error {
		u := cloneCommandPrefix.ReplaceAllString(strings.TrimSpace(input), "")
		if err := git.CheckCloneURL(u); err != nil {
			return err
		}
		applog.Go(func() {
			parent, err := picker.PickFolder(fmt.Sprintf("Choose a folder to clone %s into", u))
			if err != nil {
				log.Printf("clone: pick folder: %v", err)
				return
			}
			if parent != "" {
				g.post(func() { g.startClone(u, parent, recursive) })
			}
		})
		return nil
	})
}

func (g *Git) startClone(u, parent string, recursive bool) {
	title := fmt.Sprintf("Cloning git repository \"%s\"", u)
	if t := g.taskNamed(title); t != nil {
		g.h.Notify(title + " is still running.")
		return
	}
	dest := git.FreeCloneDir(parent, git.CloneDirName(u))
	ctx, cancel := context.WithCancel(g.ctx)
	t := g.addTask(title, cancel, true, false)
	t.detached = true
	sink := &progressSink{post: g.post, set: t.report}
	applog.Go(func() {
		err := git.Clone(ctx, u, dest, recursive, sink.line)
		cancel()
		g.post(func() {
			g.removeTask(t)
			switch {
			case errors.Is(err, context.Canceled):
			case err != nil:
				g.showError("Clone failed", err)
			default:
				g.offerOpenClone(dest)
			}
		})
	})
}

func (g *Git) offerOpenClone(dest string) {
	if _, ok := g.h.(folderOpener); !ok {
		return
	}
	g.choose(question{message: cloneOpenMessage, actions: []string{cloneOpenLabel, cloneOpenNewLabel}}, func(i int) {
		g.openFolderAt(dest, i == 1)
	})
}
