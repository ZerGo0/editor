package filediff

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var (
	cardInset  = token.GapControl.Px()
	CardGap    = token.GapGroup.Px()
	cardRadius = token.RadiusCard.Px()
)

func cardPadding(gap float32) s.Attr { return s.Padding(0, cardInset, gap, cardInset) }

func cardSlot(gap float32) ui.Element {
	return ui.Column().Style(s.Width(s.Fill), s.NoShrink(true), cardPadding(gap))
}

func Body(children func()) {
	p := token.Of()
	bw := token.BorderWidth.Px()
	cardSlot(CardGap).Key("file-body").Children(func() {
		ui.Column().Style(s.Width(s.Fill), s.BorderColor(p.Border.Default), s.BorderWidth(0, bw, bw, bw), s.Radius(0, 0, cardRadius, cardRadius)).Children(children)
	})
}
