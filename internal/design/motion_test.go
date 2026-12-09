package design

import (
	"go/ast"
	"go/parser"
	"go/token"
	"io/fs"
	"path/filepath"
	"strings"
	"testing"
)

var (
	motionUICalls    = map[string]bool{"Animate": true, "NewAnimated": true, "NewAnimatedColor": true, "Spring": true, "Keyframes": true, "NewTimeline": true}
	motionUITypes    = map[string]bool{"Transition": true, "ContentTransition": true, "Animation": true, "SpringOptions": true}
	motionUIValues   = map[string]bool{"Smooth": true, "Snappy": true, "Bouncy": true}
	motionStyleCalls = map[string]bool{"Enter": true, "Exit": true}
	motionMethods    = map[string]bool{"ContentTransition": true, "ChildExit": true}
)

func TestNoMotion(t *testing.T) {
	fset := token.NewFileSet()
	dirs := append([]string{"internal/design"}, ruleDirs...)
	for _, dir := range dirs {
		err := filepath.WalkDir(filepath.Join(repoRoot, dir), func(path string, d fs.DirEntry, err error) error {
			if err != nil || d.IsDir() || !strings.HasSuffix(path, ".go") || strings.HasSuffix(path, "_test.go") {
				return err
			}
			f, err := parser.ParseFile(fset, path, nil, 0)
			if err != nil {
				return err
			}
			im := importsOf(f)
			ast.Inspect(f, func(n ast.Node) bool {
				if name := motionUse(im, n); name != "" {
					t.Errorf("%s: %s animates; the app has no motion, set the target value directly", fset.Position(n.Pos()), name)
					return false
				}
				return true
			})
			return nil
		})
		if err != nil {
			t.Fatal(err)
		}
	}
}

func motionUse(im imports, n ast.Node) string {
	switch n := n.(type) {
	case *ast.CompositeLit:
		if name, ok := im.sel(n.Type, uiPath); ok && motionUITypes[name] {
			return "ui." + name
		}
	case *ast.CallExpr:
		sel, ok := n.Fun.(*ast.SelectorExpr)
		if !ok {
			return ""
		}
		name := sel.Sel.Name
		switch {
		case im.is(sel.X, uiPath):
			if motionUICalls[name] {
				return "ui." + name
			}
		case im.is(sel.X, stylePath):
			if motionStyleCalls[name] {
				return "style." + name
			}
		case motionMethods[name]:
			return name
		}
	case *ast.SelectorExpr:
		if name, ok := im.sel(n, uiPath); ok && motionUIValues[name] {
			return "ui." + name
		}
	}
	return ""
}
