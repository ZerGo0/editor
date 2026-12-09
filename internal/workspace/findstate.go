package workspace

import (
	"github.com/ZerGo0/editor/internal/findwidget"
	"github.com/egoist/mygo/ui/editor"
)

const findWidgetStateKey = "findwidget.state"

func (w *Workspace) initFindWidget() {
	sh := findwidget.NewShared()
	sh.Steps = func() []editor.Binding { return w.env.Keys.Current.FindSteps() }
	w.views.Load(findWidgetStateKey, sh)
	w.views.Track(findWidgetStateKey, func() any { return sh })
	w.search.widget = sh
}
