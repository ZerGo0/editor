//go:build e2e

package main

import (
	"bytes"
	"fmt"
	"os"
	"os/exec"
	"regexp"
	"strconv"
	"strings"
	"time"
)

const (
	frameWait     = 5 * time.Second
	activateWait  = 2 * time.Second
	keyGap        = 30 * time.Millisecond
	frontmostTrue = "true"
)

var frameLine = regexp.MustCompile(`mygo: frame \d+ took ([0-9.]+) ms`)

func pressKeys(s state, names []string) error {
	if len(names) == 0 {
		return fmt.Errorf("key needs at least one key, as Cmd+X")
	}
	return driven(s, func(p *poster) error {
		keys := make([]keyPress, len(names))
		for i, name := range names {
			k, err := p.parseKey(name)
			if err != nil {
				return err
			}
			keys[i] = k
		}
		for i, k := range keys {
			if err := measure(s, names[i], func() { p.key(k) }); err != nil {
				return err
			}
		}
		return nil
	})
}

func typeText(s state, text string) error {
	return driven(s, func(p *poster) error {
		return measure(s, strconv.Quote(text), func() {
			for _, r := range text {
				p.char(r)
			}
		})
	})
}

func driven(s state, fn func(*poster) error) error {
	p, err := newPoster()
	if err != nil {
		return err
	}
	front, err := frontmostPID()
	if err != nil {
		return err
	}
	if err := activate(s.PID); err != nil {
		return err
	}
	defer func() {
		if front != s.PID {
			_ = setFrontmost(front)
		}
	}()
	return fn(p)
}

func measure(s state, what string, send func()) error {
	if pid, err := frontmostPID(); err != nil || pid != s.PID {
		return fmt.Errorf("the instance lost the focus before %s: no keys sent", what)
	}
	before, err := os.ReadFile(s.Log)
	if err != nil {
		return err
	}
	sent := time.Now()
	send()
	deadline := sent.Add(frameWait)
	for time.Now().Before(deadline) {
		data, err := os.ReadFile(s.Log)
		if err != nil {
			return err
		}
		if m := frameLine.FindSubmatch(data[min(len(before), len(data)):]); m != nil {
			fmt.Printf("%s: first frame %s after the key, built in %s ms\n", what, time.Since(sent).Round(time.Millisecond), m[1])
			time.Sleep(keyGap)
			return nil
		}
		time.Sleep(pollInterval)
	}
	fmt.Printf("%s: no frame within %s\n", what, frameWait)
	return nil
}

func osascript(script string) (string, error) {
	out, err := exec.Command("osascript", "-e", script).CombinedOutput()
	if err != nil {
		return "", fmt.Errorf("osascript: %w: %s", err, bytes.TrimSpace(out))
	}
	return strings.TrimSpace(string(out)), nil
}

func frontmostPID() (int, error) {
	out, err := osascript(`tell application "System Events" to get unix id of first process whose frontmost is true`)
	if err != nil {
		return 0, err
	}
	return strconv.Atoi(out)
}

func setFrontmost(pid int) error {
	_, err := osascript(fmt.Sprintf(`tell application "System Events" to set frontmost of (first process whose unix id is %d) to true`, pid))
	return err
}

func activate(pid int) error {
	if err := setFrontmost(pid); err != nil {
		return fmt.Errorf("bring the instance to the front (the terminal needs Accessibility access): %w", err)
	}
	deadline := time.Now().Add(activateWait)
	for time.Now().Before(deadline) {
		out, err := osascript(fmt.Sprintf(`tell application "System Events" to get frontmost of (first process whose unix id is %d)`, pid))
		if err == nil && out == frontmostTrue {
			return nil
		}
		time.Sleep(pollInterval)
	}
	return fmt.Errorf("the instance did not come to the front within %s", activateWait)
}
