package gitui

import (
	"math"

	"github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type logColumn int

const (
	colAuthor logColumn = iota
	colDate
	colHash
	logColumnCount
)

const (
	subjectColumnTitle = "Subject"
	maxColumnFactor    = 4
)

var logColumnTitles = [logColumnCount]string{"Author", "Date", "Hash"}

type logWidths [logColumnCount]float32

func defaultColumnWidth(col logColumn) float32 {
	switch col {
	case colAuthor:
		return authorWidth()
	case colDate:
		return token.ColumnMedium.Px()
	}
	return token.ColumnSmall.Px()
}

func minColumnWidth() float32 { return token.ColumnSmall.Px() / half }

func columnGap() float32 { return token.GapControl.Px() }

func maxColumnWidth() float32 { return maxColumnFactor * token.ColumnMedium.Px() }

func (w logWidths) of(col logColumn) float32 {
	if w[col] > 0 {
		return w[col]
	}
	return defaultColumnWidth(col)
}

func (w logWidths) clamped() logWidths {
	for col := range logColumnCount {
		if w[col] > 0 {
			w[col] = min(max(w[col], minColumnWidth()), maxColumnWidth())
		}
	}
	return w
}

func (s *logState) columnHeader() {
	if s.g == nil {
		return
	}
	gw := s.lanesWidth
	anyShown := func() bool {
		cols := s.columns(gw.Get(), 0)
		return cols.author || cols.date || cols.hash
	}
	padding := func() style.Edges {
		room := s.rowRoom(gw.Get())
		end := token.PadRow.Px() + room - float32(math.Floor(float64(room)))
		return style.Pad(token.Space0.Px(), end, token.Space0.Px(), token.PadRow.Px())
	}
	subjectMargin := func() style.Edges { return style.Pad(0, 0, 0, gw.Get()+token.GapRowIcon.Px()) }
	ui.Show(anyShown, func() {
		headerRow("Log Columns").Style(style.Padding(padding)).Children(func() {
			columnTitle(subjectColumnTitle).Style(style.Grow(1), style.Shrink(1), style.MinWidth(0), style.Margin(subjectMargin))
			for col := range logColumnCount {
				ui.Show(func() bool {
					cols := s.columns(gw.Get(), 0)
					return *cols.shown(col)
				}, func() { s.columnCell(col) })
			}
		})
	})
}

func headerRow(label string) ui.Element {
	p := token.Of()
	return ui.Row().Style(style.Width(style.Fill), style.Height(token.HeaderHeight.Px()), style.NoShrink(true), style.Gap(columnGap()), style.Align(style.Center), style.BorderColor(p.Border.Default), style.BorderWidth(0, 0, token.BorderWidth.Px(), 0)).Role(ui.RoleGroup).Label(label)
}

func columnTitle(title string) ui.Element {
	return token.TextCaption.Apply(ui.Text(title)).Style(style.FontWeight(style.Weight(token.WeightSemibold)), style.TextColor(token.Of().Text.Secondary), style.SingleLine(true))
}

func (s *logState) columnCell(col logColumn) {
	title := logColumnTitles[col]
	offset := -(columnGap() + token.SashSize.Px()) / half
	ui.Row().Style(style.Width(func() float32 { return s.widths().of(col) }), style.Height(style.Fill), style.NoShrink(true), style.Align(style.Center)).Children(func() {
		columnTitle(title).Style(style.Shrink(1), style.MinWidth(0))
		pane.Sash(pane.SashOptions{Label: "Resize " + title + " Column", OnResize: func(r pane.SashResult) { s.resizeColumn(col, r) }}).
			Style(style.Top(0), style.Bottom(0), style.Left(offset))
	})
}

func (s *logState) resizeColumn(col logColumn, r pane.SashResult) {
	widths := s.g.columns.Peek()
	w := widths.of(col)
	switch {
	case r.Reset:
		widths[col] = 0
	case r.Delta != 0:
		slack := s.columns(s.lanesWidth.Peek(), 0).slack
		widths[col] = min(max(w-r.Delta, minColumnWidth()), maxColumnWidth(), w+slack)
	default:
		return
	}
	s.g.columns.Set(widths)
}
