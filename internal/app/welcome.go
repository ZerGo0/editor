package app

import (
	"os"
	"path/filepath"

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

// TODO(mygo 1.0): ui.ListState is gone: List takes items, a key and a row function; selection is a *ui.Signal[K] or a *ui.Set[K]
type welcomeState struct {
	list    ui.ListState
	row     int
	missing map[string]bool
	notice  *unopened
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
		win.Update(func() {})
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

func (a *App) checkRecent() {
	missing := map[string]bool{}
	for _, root := range a.store.State.Recent {
		if info, err := os.Stat(root); err != nil || !info.IsDir() {
			missing[root] = true
		}
	}
	a.home.missing = missing
}

func (a *App) welcomeView() {
	c := ui.Current()
	c.SetZoom(workspace.Zoom(a.settings.Int(settings.ZoomLevel)))
	p := workspace.ApplyTheme(a.settings)
	// TODO(mygo 1.0): .Background(p.Layer.Editor) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Background(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	root := c.Root().Style(s.Background(p.Layer.Editor))
	// TODO(mygo 1.0): DroppedFiles() is gone: use .OnFileDrop(func(files []string) { … })
	for _, path := range root.DroppedFiles() {
		a.openPath(path)
	}
	// TODO(mygo 1.0): .Padding(token.PadView.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Padding(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	// TODO(mygo 1.0): .Gap(token.GapSection.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill), s.Padding(token.PadView.Px()), s.Gap(token.GapSection.Px())).Children(func() {
		design.Inline(token.GapGroup, func() {
			if logo := resources.Logo(); logo != nil {
				// TODO(mygo 1.0): .Size(token.IconButtonSize.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Width(func() … {…}), s.Height(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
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
	n := a.home.notice
	if n == nil {
		return
	}
	o := feedback.NoticeOptions{Tone: token.ToneWarning, Text: n.message, OnDismiss: func() { a.home.notice = nil }}
	if n.recent != "" {
		o.Action, o.OnAction = removeRecent, func() { a.removeRecent(n.recent) }
	}
	feedback.Notice(o)
}

func (a *App) welcomeStart() {
	design.Inline(token.GapControl, func() {
		a.commandButton(openFolderID, "Open Folder...", action.ButtonOptions{Variant: action.Primary, Icon: icons.FolderOpen, ID: "open-folder"}).OnClick(func() {
			a.openFolderDialog(a.welcome)
		})
		a.commandButton(openFileID, "Open File...", action.ButtonOptions{Icon: icons.File, ID: "open-file"}).OnClick(func() {
			a.openFileDialog(a.welcome)
		})
		if action.Button(newFileTitle+"...", action.ButtonOptions{Icon: icons.FileAdd, ID: "new-file", Tooltip: newFileTooltip}).Clicked() {
			a.newFileDialog(a.welcome)
		}
	})
}

func (a *App) commandButton(id, label string, o action.ButtonOptions) ui.Element {
	o.Keys = a.keys.Current.Label(id)
	return action.Button(label, o)
}

func (a *App) recentProjects() {
	recent := a.store.State.Recent
	a.home.list.Selected = &a.home.row
	l := list.View(&a.home.list, len(recent), list.ViewOptions{Label: recentTitle, Empty: func() {
		feedback.Empty(feedback.EmptyOptions{Icon: icons.FolderOpen, Title: "No recent projects", Message: "Open a folder to start."})
	}}, func(i int) list.Item {
		root := recent[i]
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
				if action.IconButton(icons.Close, "Remove "+name+" from Recent Projects", action.IconOptions{Tooltip: removeRecent, ID: "remove"}).Clicked() {
					a.removeRecent(root)
				}
			},
		}
		if a.home.missing[root] {
			gone := "The folder " + name + " no longer exists"
			it.Muted, it.Tooltip = true, gone
			it.Pills = []list.Pill{{Text: missingFolder, Icon: icons.Warning, Tone: token.ToneWarning, Tooltip: gone}}
		}
		return it
	}).Grow(1).FillWidth()
	row := a.home.row
	if row < 0 || row >= len(recent) || !l.FocusWithin() {
		return
	}
	switch {
	case l.Submitted():
		a.openPath(recent[row])
	case l.Shortcut(0, ui.KeyBackspace) || l.Shortcut(0, ui.KeyDelete) || l.Shortcut(ui.Cmd, ui.KeyBackspace):
		a.removeRecent(recent[row])
		a.home.row = min(row, len(recent)-2)
	}
}

func (a *App) welcomeLinks() {
	pw := a.lastActiveWindow()
	if pw == nil {
		return
	}
	design.Inline(token.GapControl, func() {
		for _, link := range []struct{ id, label string }{{settingsID, "Settings"}, {keybindingsID, "Keyboard Shortcuts"}} {
			a.commandButton(link.id, link.label, action.ButtonOptions{Variant: action.Ghost, Icon: icons.Settings, ID: link.id}).OnClick(func() {
				a.runMenuCommand(link.id, pw.win)
			})
		}
	})
}

func (a *App) removeRecent(root string) {
	a.store.RemoveRecent(root)
	if n := a.home.notice; n != nil && n.recent == root {
		a.home.notice = nil
	}
	a.saveSession()
	a.refreshMenu()
}
