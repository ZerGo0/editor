package feedback

import (
	"strings"

	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const captionTrim = ".… "

var (
	loadingShape = s.Of(s.Align(s.Center), s.Gap(token.GapControl.Px()))
	spinnerLarge = s.Of(s.Width(token.SpinnerSizeLarge.Px()), s.Height(token.SpinnerSizeLarge.Px()))
)

func LoadingPane(text string) ui.Element {
	p := token.Of()
	shown := pastDelay()
	return ui.Column().Style(loadingShape).Role(ui.RoleProgress).Busy(true).Label(text).Children(func() {
		ui.Show(shown, func() {
			ui.Spinner().Style(spinnerLarge, s.TextColor(p.Text.Secondary)).AccessHidden(true)
			ui.Text(strings.TrimRight(text, captionTrim)).Style(token.TextLabel.Attr(), s.TextColor(p.Text.Secondary)).AccessHidden(true)
		})
	})
}

func pastDelay() *ui.Signal[bool] {
	shown := ui.NewSignal(false)
	ui.OnCleanup(ui.Current().After(token.SpinnerDelay, func() { shown.Set(true) }))
	return shown
}
