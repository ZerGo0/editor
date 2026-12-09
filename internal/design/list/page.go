package list

import (
	"runtime"
	"slices"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var pageSteps = map[ui.Key]int{ui.KeyPageDown: 1, ui.KeyPageUp: -1}

type pager interface {
	OnKey(fn func(ui.KeyEvent) bool) ui.Element
	Visible() (first, last int)
	ExtendTo(i int)
	ScrollTo(i int, align s.Alignment, a ...ui.Animation)
}

func pageKeys[K comparable](l pager, keys func() []K, sel *ui.Signal[K], many *ui.Set[K]) {
	if runtime.GOOS != "darwin" || sel == nil {
		return
	}
	l.OnKey(func(k ui.KeyEvent) bool {
		dir := pageSteps[k.Key]
		extend := many != nil && k.Mods == ui.Shift
		if dir == 0 || k.Mods != 0 && !extend {
			return false
		}
		all := keys()
		if len(all) == 0 {
			return false
		}
		first, end := l.Visible()
		to := pageTarget(slices.Index(all, sel.Peek()), first, end-1, len(all), dir)
		if extend {
			l.ExtendTo(to)
		} else {
			sel.Set(all[to])
			if many != nil {
				many.Replace(all[to])
			}
		}
		l.ScrollTo(to, 0)
		return true
	})
}

func pageTarget(cur, first, last, n, dir int) int {
	span := max(1, last-first)
	to := cur
	switch {
	case cur < 0 || cur >= n:
		to = max(first, 0)
	case dir > 0 && cur < last:
		to = last
	case dir > 0:
		to = cur + span
	case cur > first:
		to = first
	default:
		to = cur - span
	}
	return max(0, min(to, n-1))
}
