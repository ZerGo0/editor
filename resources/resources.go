package resources

import (
	_ "embed"
	"fmt"
	"sync"

	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/ui"
)

//go:embed icon.svg
var iconSVG []byte

//go:embed fonts/OpenMonoNerd-Regular.ttf
var fontRegular []byte

//go:embed fonts/OpenMonoNerd-Bold.ttf
var fontBold []byte

//go:embed fonts/OpenMonoNerd-Italic.ttf
var fontItalic []byte

//go:embed fonts/OpenMonoNerd-BoldItalic.ttf
var fontBoldItalic []byte

//go:embed skeleton/EditorSkeleton.ttf
var skeletonFont []byte

var (
	logoOnce sync.Once
	logo     *ui.SVG
	fontOnce sync.Once
	fontErr  error
)

func Logo() *ui.SVG {
	logoOnce.Do(func() {
		svg, err := ui.ParseSVG(iconSVG)
		if err == nil {
			logo = svg
		}
	})
	return logo
}

func RegisterFonts() error {
	fontOnce.Do(func() {
		fontErr = registerFonts([][]byte{fontRegular, fontBold, fontItalic, fontBoldItalic})
		if fontErr == nil {
			fontErr = registerSkeletonFont()
		}
	})
	return fontErr
}

func registerFonts(faces [][]byte) error {
	for i, data := range faces {
		if err := ui.RegisterFont(data, token.FontEditor); err != nil {
			return fmt.Errorf("register bundled font %d: %w", i, err)
		}
	}
	return nil
}

func registerSkeletonFont() error {
	if err := ui.RegisterFont(skeletonFont, token.FontSkeleton); err != nil {
		return fmt.Errorf("register skeleton font: %w", err)
	}
	return nil
}
