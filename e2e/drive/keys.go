//go:build e2e

package main

import (
	"fmt"
	"strings"
	"time"
	"unicode"
	"unicode/utf16"

	"github.com/ebitengine/purego"
)

const (
	coreGraphicsPath          = "/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics"
	coreFoundationPath        = "/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation"
	flagShift          uint64 = 1 << 17
	flagControl        uint64 = 1 << 18
	flagOption         uint64 = 1 << 19
	flagCommand        uint64 = 1 << 20
	keyHold                   = 10 * time.Millisecond
	anyKeyCode         uint16 = 0
	hidEventTap        uint32 = 0
	charKeyCodes       uint16 = 64
	maxKeyChars               = 4
)

type keyPress struct {
	code  uint16
	flags uint64
}

var modifierFlags = map[string]uint64{
	"cmd": flagCommand, "command": flagCommand, "cmdorctrl": flagCommand, "super": flagCommand,
	"shift": flagShift, "ctrl": flagControl, "control": flagControl, "alt": flagOption, "option": flagOption,
}

var namedKeys = map[string]uint16{
	"enter": 36, "return": 36, "tab": 48, "space": 49, "backspace": 51, "escape": 53, "esc": 53,
	"delete": 117, "home": 115, "end": 119, "pageup": 116, "pagedown": 121,
	"left": 123, "right": 124, "down": 125, "up": 126,
	"f1": 122, "f2": 120, "f3": 99, "f4": 118, "f5": 96, "f6": 97, "f7": 98, "f8": 100,
	"f9": 101, "f10": 109, "f11": 103, "f12": 111,
}

func (p *poster) parseKey(name string) (keyPress, error) {
	parts := strings.Split(name, "+")
	var k keyPress
	for _, mod := range parts[:len(parts)-1] {
		f, ok := modifierFlags[strings.ToLower(mod)]
		if !ok {
			return k, fmt.Errorf("unknown modifier %q in %q", mod, name)
		}
		k.flags |= f
	}
	last := parts[len(parts)-1]
	if code, ok := namedKeys[strings.ToLower(last)]; ok {
		k.code = code
		return k, nil
	}
	r := []rune(strings.ToLower(last))
	if len(r) == 1 {
		if code, ok := p.chars[r[0]]; ok {
			k.code = code
			return k, nil
		}
	}
	return k, fmt.Errorf("unknown key %q in %q", last, name)
}

type poster struct {
	chars      map[rune]uint16
	create     func(source uintptr, code uint16, down bool) uintptr
	getUnicode func(event uintptr, max uint64, length *uint64, chars *uint16)
	setFlags   func(event uintptr, flags uint64)
	setUnicode func(event uintptr, length uint64, chars *uint16)
	post       func(tap uint32, event uintptr)
	release    func(ref uintptr)
}

func newPoster() (*poster, error) {
	cg, err := purego.Dlopen(coreGraphicsPath, purego.RTLD_NOW|purego.RTLD_GLOBAL)
	if err != nil {
		return nil, err
	}
	cf, err := purego.Dlopen(coreFoundationPath, purego.RTLD_NOW|purego.RTLD_GLOBAL)
	if err != nil {
		return nil, err
	}
	p := &poster{}
	purego.RegisterLibFunc(&p.create, cg, "CGEventCreateKeyboardEvent")
	purego.RegisterLibFunc(&p.setFlags, cg, "CGEventSetFlags")
	purego.RegisterLibFunc(&p.setUnicode, cg, "CGEventKeyboardSetUnicodeString")
	purego.RegisterLibFunc(&p.post, cg, "CGEventPost")
	purego.RegisterLibFunc(&p.release, cf, "CFRelease")
	purego.RegisterLibFunc(&p.getUnicode, cg, "CGEventKeyboardGetUnicodeString")
	p.chars = p.layoutChars()
	return p, nil
}

func (p *poster) layoutChars() map[rune]uint16 {
	chars := map[rune]uint16{}
	for code := range charKeyCodes {
		ev := p.create(0, code, true)
		var n uint64
		var buf [maxKeyChars]uint16
		p.getUnicode(ev, maxKeyChars, &n, &buf[0])
		p.release(ev)
		if n != 1 {
			continue
		}
		r := unicode.ToLower(rune(buf[0]))
		if _, ok := chars[r]; !ok {
			chars[r] = code
		}
	}
	return chars
}

func (p *poster) send(code uint16, flags uint64, char rune, down bool) {
	ev := p.create(0, code, down)
	p.setFlags(ev, flags)
	if char != 0 {
		units := utf16.Encode([]rune{char})
		p.setUnicode(ev, uint64(len(units)), &units[0])
	}
	p.post(hidEventTap, ev)
	p.release(ev)
}

func (p *poster) key(k keyPress) {
	p.send(k.code, k.flags, 0, true)
	time.Sleep(keyHold)
	p.send(k.code, k.flags, 0, false)
}

func (p *poster) char(r rune) {
	p.send(anyKeyCode, 0, r, true)
	p.send(anyKeyCode, 0, r, false)
	time.Sleep(keyHold)
}
