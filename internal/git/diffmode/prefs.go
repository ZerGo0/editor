package diffmode

import (
	"github.com/ZerGo0/editor/internal/git"
	"github.com/egoist/mygo/ui"
)

type Options struct {
	Whitespace git.WhitespaceMode
	ShowMoves  bool
}

type SessionOptions struct {
	Whitespace *ui.Signal[git.WhitespaceMode]
	ShowMoves  *ui.Signal[bool]
}

var Session = SessionOptions{Whitespace: ui.NewSignal(git.WhitespaceNone), ShowMoves: ui.NewSignal(true)}

func (o SessionOptions) Get() Options {
	return Options{Whitespace: o.Whitespace.Get(), ShowMoves: o.ShowMoves.Get()}
}

func (o SessionOptions) Set(v Options) {
	o.Whitespace.Set(v.Whitespace)
	o.ShowMoves.Set(v.ShowMoves)
}

type WhitespaceChoice struct {
	Mode  git.WhitespaceMode
	Label string
}

var WhitespaceChoices = []WhitespaceChoice{
	{git.WhitespaceNone, "Do not ignore"},
	{git.WhitespaceTrim, "Trim whitespaces"},
	{git.WhitespaceIgnore, "Ignore whitespaces"},
	{git.WhitespaceIgnoreBlank, "Ignore whitespaces and empty lines"},
}
