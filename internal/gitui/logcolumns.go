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

func (s *logState) columnHeader(gw float32) {
	if s.g == nil {
		return
	}
	cols := s.columns(gw, 0)
	if !cols.author && !cols.date && !cols.hash {
		return
	}
	room := s.rowRoom(gw)
	end := token.PadRow.Px() + room - float32(math.Floor(float64(room)))
	// TODO(mygo 1.0): .Padding(token.Space0.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Padding(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	headerRow("Log Columns").Style(style.Padding(token.Space0.Px(), end, token.Space0.Px(), token.PadRow.Px())).Children(func() {
		// TODO(mygo 1.0): .Margin(gw + token.GapRowIcon.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Margin(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		columnTitle(subjectColumnTitle).Style(style.Grow(1), style.Shrink(1), style.MinWidth(0), style.Margin(0, 0, 0, gw+token.GapRowIcon.Px()))
		for col := range logColumnCount {
			if *cols.shown(col) {
				s.columnCell(col, cols.slack)
			}
		}
	})
}

func headerRow(label string) ui.Element {
	p := token.Of()
	// TODO(mygo 1.0): .Height(token.HeaderHeight.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Height(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	// TODO(mygo 1.0): .Gap(columnGap()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	// TODO(mygo 1.0): .BorderWidth(token.BorderWidth.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.BorderWidth(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	// TODO(mygo 1.0): .BorderColor(p.Border.Default) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.BorderColor(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	return ui.Row().Key(label).Style(style.Width(style.Fill), style.Height(token.HeaderHeight.Px()), style.NoShrink(true), style.Gap(columnGap()), style.Align(style.Center), style.BorderColor(p.Border.Default), style.BorderWidth(0, 0, token.BorderWidth.Px(), 0)).Role(ui.RoleGroup).Label(label)
}

func columnTitle(title string) ui.Element {
	return token.TextCaption.Apply(ui.Text(title)).FontWeight(token.WeightSemibold).TextColor(token.Of().Text.Secondary).SingleLine()
}

func (s *logState) columnCell(col logColumn, slack float32) {
	c := ui.Current()
	widths := &s.g.layout.Columns
	w := widths.of(col)
	title := logColumnTitles[col]
	offset := -(columnGap() + token.SashSize.Px()) / half
	// TODO(mygo 1.0): .Width(w) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Width(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	ui.Row().Key(col).Style(style.Width(w), style.Height(style.Fill), style.NoShrink(true), style.Align(style.Center)).Children(func() {
		columnTitle(title).Style(style.Shrink(1), style.MinWidth(0))
		// TODO(mygo 1.0): c.Key is gone: give an element its key with .Key(k), and keyed rows with ui.For
		sash, r := pane.Sash(c.Key("sash"), pane.SashOptions{Label: "Resize " + title + " Column"})
		sash.Top(0).Bottom(0).Left(offset)
		switch {
		case r.Reset:
			widths[col] = 0
			// TODO(mygo 1.0): c.Invalidate is gone: change a signal, and what reads it updates (from a goroutine, in c.Post)
			c.Invalidate()
		case r.Delta != 0:
			widths[col] = min(max(w-r.Delta, minColumnWidth()), maxColumnWidth(), w+slack)
			c.Invalidate()
		}
	})
}
