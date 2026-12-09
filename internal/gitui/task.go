package gitui

import (
	"context"
	"math"
	"slices"
	"strconv"

	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/egoist/mygo/ui"
)

const (
	cancelCommand = "git.cancel"
	cancelPrefix  = "Cancel "
	percentScale  = 100
	ellipsis      = "..."
)

type taskProgress struct {
	phase string
	line  string
	value float64
}

type task struct {
	title      string
	progress   *ui.Signal[taskProgress]
	cancel     context.CancelFunc
	cancelable bool
	blocking   bool
	detached   bool
}

func (g *Git) addTask(title string, cancel context.CancelFunc, cancelable, blocking bool) *task {
	t := &task{title: title, progress: ui.NewSignal(taskProgress{value: feedback.Indeterminate}), cancel: cancel, cancelable: cancelable, blocking: blocking}
	g.tasks.Set(append(slices.Clone(g.tasks.Peek()), t))
	if blocking {
		g.busy.Set(title)
	}
	return t
}

func (g *Git) removeTask(t *task) {
	if t == nil {
		return
	}
	g.tasks.Set(slices.DeleteFunc(slices.Clone(g.tasks.Peek()), func(o *task) bool { return o == t }))
	if t.blocking {
		g.busy.Set("")
	}
}

func (g *Git) currentTask() *task {
	tasks := g.tasks.Get()
	if len(tasks) == 0 {
		return nil
	}
	return tasks[len(tasks)-1]
}

func (g *Git) isBusy() bool {
	return g.busy.Get() != ""
}

func (g *Git) remoteTask() *task {
	for _, t := range g.tasks.Get() {
		if t.cancelable && !t.detached {
			return t
		}
	}
	return nil
}

func (g *Git) taskNamed(title string) *task {
	for _, t := range g.tasks.Get() {
		if t.title == title {
			return t
		}
	}
	return nil
}

func (g *Git) cancelTask() {
	tasks := g.tasks.Peek()
	for i := len(tasks) - 1; i >= 0; i-- {
		if t := tasks[i]; t.cancelable {
			t.cancel()
			return
		}
	}
	g.h.Notify("No Git operation that can be cancelled is running.")
}

func (t *task) report(line string) {
	if t == nil {
		return
	}
	p := t.progress.Peek()
	p.line = line
	if phase, done, ok := git.ParseProgress(line); ok {
		p.phase, p.value = phase, done
	}
	t.progress.Set(p)
}

func (t *task) fraction() float64 {
	return t.progress.Get().value
}

func (t *task) label() string {
	p := t.progress.Get()
	switch {
	case p.phase != "":
		return t.title + ": " + p.phase
	case p.line != "":
		return t.title + ": " + p.line
	}
	return t.title + ellipsis
}

func (t *task) statusText() string {
	value := t.fraction()
	if value < 0 {
		return t.title + ellipsis
	}
	return t.title + " " + strconv.Itoa(int(math.Round(value*percentScale))) + "%"
}

func (t *task) cancelLabel() string {
	return cancelPrefix + t.title
}
