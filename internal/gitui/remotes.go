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

type remotesState struct {
	open     *ui.Signal[bool]
	selected *ui.Signal[string]
	editing  *ui.Signal[bool]
	original *ui.Signal[string]
	name     *ui.Signal[string]
	url      *ui.Signal[string]
}

func newRemotesState() remotesState {
	return remotesState{
		open:     ui.NewSignal(false),
		selected: ui.NewSignal(""),
		editing:  ui.NewSignal(false),
		original: ui.NewSignal(""),
		name:     ui.NewSignal(""),
		url:      ui.NewSignal(""),
	}
}

func (s *remotesState) edit(original, name, url string) {
	s.original.Set(original)
	s.name.Set(name)
	s.url.Set(url)
	s.editing.Set(true)
}

func (g *Git) openRemotes() {
	if !g.ready() {
		return
	}
	s := &g.remotes
	s.selected.Set("")
	s.editing.Set(false)
	s.open.Set(true)
	g.refreshNow()
}

func (g *Git) remotesDialog() {
	s := &g.remotes
	g.closeWhenUnavailable(s.open)
	modal(s.open, "Manage Remotes", token.DialogWidth, func() {
		ui.DynamicOn(s.editing.Get, func(editing bool) {
			if editing {
				g.remoteForm()
				return
			}
			g.remoteManager()
		})
	})
}

func (g *Git) remoteManager() {
	s := &g.remotes
	ui.DynamicOn(func() bool { return len(g.remoteList()) == 0 }, func(none bool) {
		if none {
			feedback.Empty(feedback.EmptyOptions{Title: "No remotes", Message: "Add a remote to fetch and push.", Action: "Add Remote...", OnAction: func() { s.edit("", "", "") }})
			return
		}
		boxedList(g.remoteList, func(rm git.Remote) string { return rm.Name },
			list.ViewOptions[git.Remote, string]{Label: "Remotes", Select: s.selected, RowLabel: func(rm git.Remote) string { return rm.Name }}, g.remoteItem)
	})
	dialog.Actions(func() {
		button("Add Remote...", nil, func() { s.edit("", "", "") })
		design.Spacer()
		button("Close", nil, func() { s.open.Set(false) })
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
			iconButton("Edit Remote "+rm.Name, icons.Edit, nil, func() { s.edit(rm.Name, rm.Name, rm.FetchURL) })
			iconButton("Remove Remote "+rm.Name, icons.Close, g.isBusy, func() { g.removeRemote(rm.Name) })
		},
		Menu: func(m *ui.Menu) {
			m.Item("Edit Remote...").OnClick(func() {
				s.edit(rm.Name, rm.Name, rm.FetchURL)
			})
			m.Item("Remove Remote").Danger().Disabled(g.isBusy()).OnClick(func() {
				g.removeRemote(rm.Name)
			})
		},
	}
}

func remoteInputs(name, url *ui.Signal[string], idPrefix string) (values func() (string, string), invalid func() bool) {
	field.TextInput("Remote Name", name, field.InputOptions{Placeholder: "Name", ID: idPrefix + "-name"})
	field.TextInput("Remote URL", url, field.InputOptions{Placeholder: "URL", AutoFocus: true, ID: idPrefix + "-url"})
	values = func() (string, string) { return strings.TrimSpace(name.Get()), strings.TrimSpace(url.Get()) }
	invalid = func() bool {
		n, u := values()
		return checkName(n) != nil || checkURL(u) != nil
	}
	return values, invalid
}

func (g *Git) remoteForm() {
	s := &g.remotes
	values, disabled := remoteInputs(s.name, s.url, "remote-form")
	label := "Add"
	if s.original.Peek() != "" {
		label = "Save"
	}
	dialogButtons(func() { s.editing.Set(false) }, label, disabled, func() {
		name, url := values()
		original := s.original.Peek()
		s.editing.Set(false)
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
