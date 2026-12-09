package app

import (
	"os"
	"path/filepath"
	"slices"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/fsutil"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/settings"
	"github.com/ZerGo0/editor/internal/workspace"
	"github.com/ZerGo0/editor/resources"
	"github.com/egoist/mygo"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	welcomeWidth   = 620
	welcomeHeight  = 460
	welcomeTitle   = "Welcome"
	recentTitle    = "Recent Projects"
	removeRecent   = "Remove from Recent Projects"
	missingFolder  = "No longer exists"
	openFolderID   = "workbench.action.files.openFolder"
	openFileID     = "workbench.action.files.openFile"
	settingsID     = "workbench.action.openSettings"
	keybindingsID  = "workbench.action.openGlobalKeybindings"
	newFileTitle   = "New File"
	newFileButton  = "Create File"
	newFileTooltip = "Create a file and open its folder"
)

type recentProject struct {
	Root    string
	Missing bool
}

type welcomeState struct {
	recent *ui.Signal[[]recentProject]
	chosen *ui.Signal[string]
	notice *ui.Signal[*unopened]
	linked *ui.Signal[bool]
	config *ui.Signal[int]
}

func newWelcomeState() welcomeState {
	return welcomeState{
		recent: ui.NewSignalFunc([]recentProject(nil), nil),
		chosen: ui.NewSignal(""),
		notice: ui.NewSignal[*unopened](nil),
		linked: ui.NewSignal(false),
		config: ui.NewSignal(0),
	}
}

func (a *App) showWelcome() {
	a.checkRecent()
	if a.welcome != nil {
		a.raise(a.welcome)
		return
	}
	a.welcome = a.newWindow(mygo.WindowOptions{
		Title:     welcomeTitle,
		Width:     welcomeWidth,
		Height:    welcomeHeight,
		MinWidth:  welcomeWidth,
		MinHeight: welcomeHeight,
		Content:   ui.View(a.welcomeView),
	})
	win := a.welcome
	win.OnFocus(func() {
		a.checkRecent()
		a.syncViewMenu()
	})
	win.OnClosed(func() {
		if a.welcome == win {
			a.welcome = nil
		}
	})
}

func (a *App) closeWelcome() {
	if a.welcome != nil {
		a.welcome.Close()
	}
}

func (a *App) updateHome(fn func()) {
	if a.welcome != nil {
		a.welcome.Update(fn)
		return
	}
	fn()
}

func (a *App) checkRecent() {
	rows := make([]recentProject, 0, len(a.store.State.Recent))
	for _, root := range a.store.State.Recent {
		info, err := os.Stat(root)
		rows = append(rows, recentProject{Root: root, Missing: err != nil || !info.IsDir()})
	}
	linked := a.lastActiveWindow() != nil
	a.updateHome(func() {
		prev := a.home.recent.Peek()
		chosen := a.home.chosen.Peek()
		at := max(slices.IndexFunc(prev, func(r recentProject) bool { return r.Root == chosen }), 0)
		a.home.recent.Set(rows)
		a.home.linked.Set(linked)
		if slices.ContainsFunc(rows, func(r recentProject) bool { return r.Root == chosen }) {
			return
		}
		next := ""
		if len(rows) > 0 {
			next = rows[min(at, len(rows)-1)].Root
		}
		a.home.chosen.Set(next)
	})
}

func (a *App) welcomeThemeSettings() design.Settings {
	a.home.config.Get()
	return workspace.ThemeSettings(a.settings)
}

func (a *App) welcomeView() {
	c := ui.Current()
	a.presentMenus(c)
	ui.Watch(a.home.config.Get, func(int, int) { c.SetZoom(workspace.Zoom(a.settings.Int(settings.ZoomLevel))) })
	design.Root(a.welcomeThemeSettings, a.welcomeContent)
}

func (a *App) welcomeContent() {
	c := ui.Current()
	p := token.Of()
	c.Root().Style(s.Background(p.Layer.Editor)).OnFileDrop(func(files []string) {
		for _, path := range files {
			a.openPath(path)
		}
	})
	ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill), s.Padding(token.PadView.Px()), s.Gap(token.GapSection.Px())).Children(func() {
		design.Inline(token.GapGroup, func() {
			if logo := resources.Logo(); logo != nil {
				ui.Image(logo).Style(s.Width(token.IconButtonSize.Px()), s.Height(token.IconButtonSize.Px()))
			}
			design.Text("Editor", token.TextHeading)
		})
		a.welcomeNotice()
		a.welcomeStart()
		design.Text(recentTitle, token.TextTitle)
		a.recentProjects()
		a.welcomeLinks()
	})
}

func (a *App) welcomeNotice() {
	ui.DynamicOn(a.home.notice.Get, func(n *unopened) {
		if n == nil {
			return
		}
		o := feedback.NoticeOptions{Tone: token.ToneWarning, Text: n.message, OnDismiss: func() { a.home.notice.Set(nil) }}
		if n.recent != "" {
			o.Action, o.OnAction = removeRecent, func() { a.removeRecent(n.recent) }
		}
		feedback.Notice(o)
	})
}

func (a *App) welcomeStart() {
	design.Inline(token.GapControl, func() {
		a.commandButton(openFolderID, "Open Folder...", action.ButtonOptions{Variant: action.Primary, Icon: icons.FolderOpen, ID: "open-folder"}).OnClick(func() {
			a.openFolderDialog(a.welcome)
		})
		a.commandButton(openFileID, "Open File...", action.ButtonOptions{Icon: icons.File, ID: "open-file"}).OnClick(func() {
			a.openFileDialog(a.welcome)
		})
		action.Button(newFileTitle+"...", action.ButtonOptions{Icon: icons.FileAdd, ID: "new-file", Tooltip: newFileTooltip}).OnClick(func() {
			a.newFileDialog(a.welcome)
		})
	})
}

func (a *App) commandButton(id, label string, o action.ButtonOptions) ui.Element {
	o.Keys = a.keys.Current.Label(id)
	return action.Button(label, o)
}

func (a *App) recentProjects() {
	opts := list.ViewOptions[recentProject, string]{Label: recentTitle, Select: a.home.chosen, Empty: func() {
		feedback.Empty(feedback.EmptyOptions{Icon: icons.FolderOpen, Title: "No recent projects", Message: "Open a folder to start."})
	}}
	list.View(a.home.recent, func(r recentProject) string { return r.Root }, opts, a.recentItem).
		OnActivate(func(r recentProject) { a.openPath(r.Root) }).
		OnKey(a.recentKey)
}

func (a *App) recentItem(r recentProject) list.Item {
	root := r.Root
	name := filepath.Base(root)
	it := list.Item{
		Label:       name,
		Description: fsutil.DisplayPath(root),
		Icon:        icons.Folder,
		Tooltip:     "Open " + name,
		OnClick:     func() { a.openPath(root) },
		Menu: func(m *ui.Menu) {
			m.Item(removeRecent).OnClick(func() {
				a.removeRecent(root)
			})
		},
		Actions: func() {
			action.IconButton(icons.Close, "Remove "+name+" from Recent Projects", action.IconOptions{Tooltip: removeRecent, ID: "remove"}).OnClick(func() {
				a.removeRecent(root)
			})
		},
	}
	if r.Missing {
		gone := "The folder " + name + " no longer exists"
		it.Muted, it.Tooltip = true, gone
		it.Pills = []list.Pill{{Text: missingFolder, Icon: icons.Warning, Tone: token.ToneWarning, Tooltip: gone}}
	}
	return it
}

func (a *App) recentKey(k ui.KeyEvent) bool {
	removing := k.Mods == 0 && (k.Key == ui.KeyBackspace || k.Key == ui.KeyDelete) || k.Mods == ui.Cmd && k.Key == ui.KeyBackspace
	root := a.home.chosen.Peek()
	if !removing || root == "" {
		return false
	}
	a.removeRecent(root)
	return true
}

func (a *App) welcomeLinks() {
	ui.Show(a.home.linked.Get, func() {
		design.Inline(token.GapControl, func() {
			for _, link := range []struct{ id, label string }{{settingsID, "Settings"}, {keybindingsID, "Keyboard Shortcuts"}} {
				a.commandButton(link.id, link.label, action.ButtonOptions{Variant: action.Ghost, Icon: icons.Settings, ID: link.id}).OnClick(func() {
					if pw := a.lastActiveWindow(); pw != nil {
						a.runMenuCommand(link.id, pw.win)
					}
				})
			}
		})
	})
}

func (a *App) removeRecent(root string) {
	a.store.RemoveRecent(root)
	a.updateHome(func() {
		if n := a.home.notice.Peek(); n != nil && n.recent == root {
			a.home.notice.Set(nil)
		}
	})
	a.checkRecent()
	a.saveSession()
	a.refreshMenu()
}
