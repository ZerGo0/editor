package fileicons

import (
	"sync"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const DefaultSize = 16

type lazySVG struct {
	once sync.Once
	svg  *ui.SVG
}

type Icon struct {
	name      string
	darkPath  string
	lightPath string
	dark      lazySVG
	light     lazySVG
}

func (i *Icon) Name() string {
	if i == nil {
		return ""
	}
	return i.name
}

func (i *Icon) View() ui.Element {
	return i.ViewSize(DefaultSize)
}

func (i *Icon) ViewSize(size float64) ui.Element {
	c := ui.Current()
	side := float32(size)
	return ui.Image(func() ui.ImageSource { return i.svg(c.Theme().Dark) }).Style(s.Width(side), s.Height(side), s.NoShrink(true))
}

func (i *Icon) variant(dark bool) (*lazySVG, string) {
	if dark {
		return &i.dark, i.darkPath
	}
	if i.lightPath != "" {
		return &i.light, i.lightPath
	}
	return &i.light, i.darkPath
}

func (i *Icon) svg(dark bool) *ui.SVG {
	if i == nil {
		return nil
	}
	slot, path := i.variant(dark)
	slot.once.Do(func() {
		data, err := svgFiles.ReadFile(svgDir + path)
		if err != nil {
			return
		}
		slot.svg, _ = ui.ParseSVG(adapt(data, dark))
	})
	return slot.svg
}
