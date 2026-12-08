package list

import (
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/egoist/mygo/ui"
)

const SkeletonRows = 6

func Skeleton(label string, n int, item func(i int) Item) ui.Element {
	return feedback.Skeleton(label, func() { Rows(n, item) })
}

func Rows(n int, item func(i int) Item) {
	for i := range n {
		it := item(i)
		Row(State{Depth: it.Depth, Branch: it.Branch, Open: it.Open}, it)
	}
}
