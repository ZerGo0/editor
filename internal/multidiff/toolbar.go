package multidiff

import (
	"fmt"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/filediff"
	"github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git/diffmode"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	keyNextChange = "F7"
	keyPrevChange = "\u21e7F7"
)

var (
	layoutNames  = []string{"Side by Side", "Unified"}
	toolbarShape = s.Of(s.Width(s.Fill), s.MinHeight(token.ToolbarHeight.Px()), s.NoShrink(true), s.Padding(token.GapInline.Px(), token.PadRow.Px()),
		s.Gap(token.GapTight.Px()), s.Align(s.Center), s.Wrap(true), s.BorderWidth(0, 0, token.BorderWidth.Px(), 0))
	groupShape   = s.Of(s.Height(token.ControlHeight.Px()), s.Gap(token.GapTight.Px()), s.Align(s.Center), s.NoShrink(true))
	summaryShape = s.Of(s.Gap(token.GapRowIcon.Px()), s.Align(s.Center), s.NoShrink(true), s.Margin(0, 0, 0, token.GapInline.Px()))
	summaryText  = s.Of(s.SingleLine(true), s.NoShrink(true))
)

func toolbarGroup(children func()) {
	ui.Row().Style(groupShape).Children(children)
}

func toolbarSeparator() { pane.Separator(true) }

func (v *View) toolbar(o Options) {
	p := token.Of()
	ui.Row().Style(toolbarShape, s.BorderColor(p.Border.Default)).
		Role(ui.RoleToolbar).Label("Diff Toolbar").FocusGroup(ui.Horizontal).Children(func() {
		toolbarGroup(func() {
			shown := ui.NewSignal(false)
			ui.Watch(v.treeShown, func(on, _ bool) { shown.Set(on) })
			action.ToggleIconButton(icons.Sidebar, "Toggle File Tree", shown, action.IconOptions{ID: "toggle-tree"}).OnChange(func() {
				on := shown.Peek()
				v.tree.shown.Set(on)
				v.tree.forced.Set(on)
			})
			ui.Row().Style(summaryShape).Children(func() {
				ui.DynamicOn(v.summary, func(sm summary) {
					noun := "files"
					if sm.files == 1 {
						noun = "file"
					}
					design.Text(fmt.Sprintf("%d %s", sm.files, noun), token.TextLabel).Style(summaryText)
					filediff.Counts(sm.adds, sm.dels)
				})
			})
			if o.Busy != nil {
				ui.Show(o.Busy, func() { feedback.Spinner(loadingLabel) })
			}
		})
		design.Spacer()
		toolbarGroup(func() {
			action.IconButton(icons.ChevronUp, "Previous Change", action.IconOptions{Keys: keyPrevChange, ID: "prev-change"}).OnClick(func() { v.step(-1) })
			action.IconButton(icons.ChevronDown, "Next Change", action.IconOptions{Keys: keyNextChange, ID: "next-change"}).OnClick(func() { v.step(1) })
			action.IconButton(icons.ArrowUp, "Previous File", action.IconOptions{Disabled: func() bool { return !v.hasFile(-1) }, ID: "prev-file"}).
				OnClick(func() { v.stepFile(-1) })
			action.IconButton(icons.ArrowDown, "Next File", action.IconOptions{Disabled: func() bool { return !v.hasFile(1) }, ID: "next-file"}).
				OnClick(func() { v.stepFile(1) })
		})
		toolbarSeparator()
		toolbarGroup(func() {
			action.IconButton(icons.CollapseAll, "Collapse All", action.IconOptions{ID: "collapse-all"}).OnClick(func() { v.setAll(false) })
			action.IconButton(icons.ExpandAll, "Expand All", action.IconOptions{ID: "expand-all"}).OnClick(func() { v.setAll(true) })
		})
		toolbarSeparator()
		toolbarGroup(func() { action.Segmented("Diff Layout", v.layout, layoutNames, action.SegmentedOptions{}) })
		toolbarSeparator()
		toolbarGroup(func() { ui.DynamicOn(v.engine, diffmode.Controls) })
		if o.Toolbar != nil {
			toolbarSeparator()
			toolbarGroup(o.Toolbar)
		}
	})
}
