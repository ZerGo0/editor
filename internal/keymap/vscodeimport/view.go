package vscodeimport

import (
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
)

const (
	ViewTitle       = "VS Code Keybindings Import"
	openKeybindings = "Open Keyboard Shortcuts (JSON)"
	noEntriesNotice = "The VS Code keybindings.json has no entries."
)

type Summary struct {
	Report          Report
	OpenKeybindings func()
}

func (s *Summary) View() {
	r := s.Report
	design.Page(ViewTitle, func() {
		design.Text(r.Headline(), token.TextStrong)
		if r.Total == 0 {
			design.Text(noEntriesNotice, token.TextParagraph)
		}
		for _, line := range r.Details() {
			design.Text(line, token.TextParagraph).Selectable()
		}
		if s.OpenKeybindings != nil {
			action.Button(openKeybindings, action.ButtonOptions{}).OnClick(s.OpenKeybindings)
		}
		for _, section := range r.Sections() {
			design.Setting(section.Title, section.Note, func() {
				design.Stack(token.GapTight, func() {
					for _, row := range section.Rows {
						design.Text(row, token.TextLabel).Selectable()
					}
				})
			})
		}
	})
}
