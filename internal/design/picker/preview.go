package picker

import (
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

type PreviewOptions struct {
	Label   string
	Title   func() string
	Message func() string
	Busy    func() bool
	Layout  *ui.Signal[Layout]
	Results *ResultsState
}

type previewShown struct {
	st      *editor.State
	busy    bool
	message string
}

var (
	previewBoxShape   = s.Of(s.Width(s.Fill), s.Grow(1), s.MinHeight(0), s.Overflow(s.Clip), s.Radius(token.RadiusControl.Px()), s.BorderWidth(token.BorderWidth.Px()))
	previewViewShape  = s.Of(s.Grow(1), s.Width(s.Fill), s.MinHeight(0))
	previewTitleShape = s.Of(s.Width(s.Fill), s.Height(token.RowHeight.Px()), s.NoShrink(true), s.Align(s.Center), s.Padding(0, token.PadRow.Px()), s.BorderWidth(0, 0, token.SeparatorWidth.Px(), 0))
	previewTitleText  = s.Of(s.SingleLine(true), s.MinWidth(0), s.Shrink(1))
	splitterShape     = s.Of(s.Position(s.Absolute), s.Left(0), s.Right(0), s.Top(-token.PadPopover.Px()), s.Height(token.SashSize.Px()), s.Cursor(s.CursorResizeRow), s.ZIndex(token.LayerSticky.Z()))
)

func text(fn func() string) func() string {
	if fn == nil {
		return func() string { return "" }
	}
	return fn
}

func Preview(st func() *editor.State, o PreviewOptions) ui.Element {
	p := token.Of()
	height, floor := s.Height(token.SearchPreviewHeight.Px()), token.RowHeight.Px()
	if o.Layout != nil {
		height, floor = s.Height(func() float32 { return o.Layout.Get().previewHeight() }), token.PaneMinHeight.Px()
	}
	message := text(o.Message)
	shown := func() previewShown {
		v := previewShown{busy: o.Busy != nil && o.Busy()}
		if st != nil && !v.busy {
			v.st = st()
		}
		if v.st == nil {
			v.message = message()
		}
		return v
	}
	pane := ui.Column().Style(s.Width(s.Fill), height, s.MinHeight(floor), s.Shrink(1))
	pane.Children(func() {
		box := ui.Column().Style(previewBoxShape, s.Background(p.Layer.Editor), s.BorderColor(p.Border.Default)).Label(o.Label)
		box.Children(func() {
			previewTitle(p, text(o.Title))
			ui.DynamicOn(shown, func(v previewShown) {
				switch {
				case v.busy:
					feedback.CodeSkeleton(v.message, feedback.SkeletonCodeLines, nil)
				case v.st == nil:
					feedback.Empty(feedback.EmptyOptions{Title: v.message})
				default:
					editor.View(v.st).Style(previewViewShape).Label(o.Label)
				}
			})
		})
		if o.Layout != nil && o.Results != nil {
			splitter(p, pane, o)
		}
	})
	return pane
}

func previewTitle(p *token.Palette, title func() string) {
	ui.Row().Style(previewTitleShape, s.BorderColor(p.Border.Section)).Children(func() {
		token.TextLabel.Apply(ui.Text(title)).Style(previewTitleText, s.TextColor(p.Text.Secondary))
	})
}

func splitter(p *token.Palette, pane ui.Element, o PreviewOptions) {
	held := ui.NewSignal(false)
	lit := s.Background(p.Accent.Focus)
	sash := ui.Box().Style(splitterShape, s.Hover(lit), s.When(held, lit)).Role(ui.RoleSplitter).Label("Resize " + o.Label).KeepFocus()
	var from, current, results float32
	sash.OnPointer(func(ev ui.PointerEvent) {
		switch {
		case ev.Button != 0:
		case ev.Kind == ui.PointerPress:
			from, current, results = ev.Window.Y, pane.LayoutBounds().H, o.Results.height()
			held.Set(true)
		case ev.Kind == ui.PointerMove && held.Peek():
			if dy := ev.Window.Y - from; dy != 0 && results > 0 {
				o.Layout.Set(o.Layout.Peek().resizedPreview(current, results, dy))
			}
		case ev.Kind == ui.PointerRelease || ev.Kind == ui.PointerCancel:
			held.Set(false)
		}
	})
}
