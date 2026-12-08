package gitui

import (
	"context"
	"errors"
	"fmt"
	"strings"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/dialog"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
)

const (
	remoteURLPrompt  = "Add remote from URL"
	remoteNamePrompt = "Please provide a remote name"
)

// TODO(mygo 1.0): ui.ListState is gone: List takes items, a key and a row function; selection is a *ui.Signal[K] or a *ui.Set[K]
type remotesState struct {
	open     bool
	list     ui.ListState
	selected int
	editing  bool
	original string
	name     string
	url      string
}

func (g *Git) openRemotes() {
	if !g.ready() {
		return
	}
	g.remotes = remotesState{open: true, selected: -1}
	g.refreshNow()
}

func (g *Git) remotesDialog() {
	s := &g.remotes
	if s.open && !g.ready() {
		s.open = false
	}
	modal(&s.open, "Manage Remotes", token.DialogWidth, func() {
		if s.editing {
			g.remoteForm()
			return
		}
		remotes := g.remoteList()
		if len(remotes) == 0 {
			feedback.Empty(feedback.EmptyOptions{Title: "No remotes", Message: "Add a remote to fetch and push.", Action: "Add Remote...", OnAction: func() {
				s.editing, s.original, s.name, s.url = true, "", "", ""
			}})
		} else {
			s.list.Key = func(i int) any { return remotes[i].Name }
			s.list.Selected = &s.selected
			boxedList(list.ViewOptions{Label: "Remotes", RowLabel: func(i int) string { return remotes[i].Name }}, &s.list, len(remotes), func(i int) list.Item { return g.remoteItem(remotes[i]) })
		}
		dialog.Actions(func() {
			if button("Add Remote...", false) {
				s.editing, s.original, s.name, s.url = true, "", "", ""
			}
			design.Spacer()
			if button("Close", false) {
				s.open = false
			}
		})
	})
}

func (g *Git) remoteItem(rm git.Remote) list.Item {
	s := &g.remotes
	return list.Item{
		Label:       rm.Name,
		Strong:      true,
		Icon:        icons.Github,
		Description: rm.FetchURL,
		Tooltip:     rm.FetchURL,
		Actions: func() {
			if iconButton("Edit Remote "+rm.Name, icons.Edit, false) {
				s.editing, s.original, s.name, s.url = true, rm.Name, rm.Name, rm.FetchURL
			}
			if iconButton("Remove Remote "+rm.Name, icons.Close, g.busy.Get() != "") {
				g.removeRemote(rm.Name)
			}
		},
		Menu: func(m *ui.Menu) {
			// TODO(mygo 1.0): this handler changes s.editing, s.original, s.name, s.url, which the view now reads once: keep it in a signal (ui.NewSignal) and give the elements showing it the signal or a function
			m.Item("Edit Remote...").OnClick(func() {
				s.editing, s.original, s.name, s.url = true, rm.Name, rm.Name, rm.FetchURL
			})
			m.Item("Remove Remote").Danger().Disabled(g.busy.Get() != "").OnClick(func() {
				g.removeRemote(rm.Name)
			})
		},
	}
}

func (g *Git) remoteForm() {
	s := &g.remotes
	field.TextInput("Remote Name", &s.name, field.InputOptions{Placeholder: "Name", ID: "remote-form-name"})
	field.TextInput("Remote URL", &s.url, field.InputOptions{Placeholder: "URL", AutoFocus: true, ID: "remote-form-url"})
	name, url := strings.TrimSpace(s.name), strings.TrimSpace(s.url)
	disabled := checkName(name) != nil || checkURL(url) != nil
	action := "Add"
	if s.original != "" {
		action = "Save"
	}
	dialogButtons(func() { s.editing = false }, action, disabled, func() {
		s.editing = false
		original := s.original
		if original == "" {
			g.addRemote(name, url)
			return
		}
		g.doSimple("Save Remote", func(ctx context.Context, r repo) error {
			if original != name {
				if err := r.RenameRemote(ctx, original, name); err != nil {
					return err
				}
			}
			return r.SetRemoteURL(ctx, name, url)
		}, nil)
	})
}

func (g *Git) removeRemote(name string) {
	g.doSimple("Remove Remote", func(ctx context.Context, r repo) error { return r.RemoveRemote(ctx, name) }, nil)
}

func (g *Git) addRemote(name, url string) {
	g.do(op{
		title:   "Add Remote",
		banner:  true,
		network: true,
		run: func(ctx context.Context, r repo, progress func(string)) (git.OpResult, error) {
			if err := r.AddRemote(ctx, name, url); err != nil {
				return git.OpResult{}, err
			}
			return git.OpResult{}, r.Fetch(ctx, name, false, progress)
		},
	})
}

func (g *Git) addRemoteFromURL() {
	if !g.ready() {
		return
	}
	g.h.Ask(remoteURLPrompt, promptAction, "", func(input string) error {
		url := strings.TrimSpace(input)
		if url == "" {
			return nil
		}
		if err := checkURL(url); err != nil {
			return err
		}
		g.post(func() { g.askRemoteName(url) })
		return nil
	})
}

func (g *Git) askRemoteName(url string) {
	g.h.Ask(remoteNamePrompt, promptAction, "", func(input string) error {
		name := sanitizeRemoteName(input)
		if name == "" {
			if strings.TrimSpace(input) == "" {
				return nil
			}
			return errors.New("Remote name format invalid")
		}
		for _, rm := range g.remoteList() {
			if rm.Name == input {
				return fmt.Errorf("Remote \"%s\" already exists.", input)
			}
		}
		g.addRemote(name, url)
		return nil
	})
}

func (g *Git) pickRemote(title, placeholder string, then func(name string)) {
	items := make([]pickItem, len(g.remoteList()))
	for i, rm := range g.remoteList() {
		items[i] = pickItem{label: rm.Name, description: rm.FetchURL, icon: icons.Github, run: func() { then(rm.Name) }}
	}
	g.openItems(title, placeholder, items)
}

func (g *Git) removeRemoteFromPicker() {
	if len(g.remoteList()) == 0 {
		g.showError(removeRemoteTitle, errors.New("Your repository has no remotes."))
		return
	}
	g.pickRemote(removeRemoteTitle, "Pick a remote to remove", g.removeRemote)
}
