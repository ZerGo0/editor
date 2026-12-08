package resources

import (
	"testing"
)

func TestLogoParses(t *testing.T) {
	if Logo() == nil {
		t.Fatal("the app logo does not parse")
	}
}

func TestBundledFontsExist(t *testing.T) {
	for i, data := range [][]byte{fontRegular, fontBold, fontItalic, fontBoldItalic, skeletonFont} {
		if len(data) == 0 {
			t.Fatalf("bundled font %d is empty", i)
		}
	}
}

func TestRegisterFontsRejectsBadData(t *testing.T) {
	if err := registerFonts([][]byte{[]byte("not a font")}); err == nil {
		t.Fatal("broken font data registered without an error")
	}
}
