//go:build e2e

package main

import (
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"time"
)

const (
	usage = `usage: go run -tags e2e ./e2e/drive <command>

  start [-headless] <path>...
                    build the e2e app and start an isolated instance with <path>... opened:
                    a visible window with real menus and clipboard, or with -headless a
                    hidden one with a fake clipboard, driven only through mygo-automation
  key <key>...      press keys with real macOS key events, as "Cmd+X" or "Shift+Down"
  type <text>       type text with real macOS key events
  status            print the socket, process and log of the instance
  stop              quit the instance and remove its files

Set EDITOR_DRIVE_NAME to run several instances side by side.
Read and act on the UI with: go tool mygo-automation open --socket <socket>`

	nameEnv        = "EDITOR_DRIVE_NAME"
	defaultName    = "default"
	stateDirName   = "editor-drive"
	stateSuffix    = ".json"
	binaryPrefix   = "editor-e2e-"
	runDirPrefix   = "editor-drive-"
	runDirRoot     = "/tmp"
	runtimeDirName = "run"
	userDirName    = "user"
	socketName     = "app.sock"
	logName        = "app.log"
	privateDirPerm = 0o700
	stateFilePerm  = 0o600
	startTimeout   = 30 * time.Second
	stopTimeout    = 10 * time.Second
	pollInterval   = 20 * time.Millisecond
)

type state struct {
	PID    int    `json:"pid"`
	Dir    string `json:"dir"`
	Socket string `json:"socket"`
	Log    string `json:"log"`
}

func main() {
	if len(os.Args) < 2 {
		fail(errors.New(usage))
	}
	args := os.Args[2:]
	var err error
	switch os.Args[1] {
	case "start":
		err = start(args)
	case "key":
		err = withApp(func(s state) error { return pressKeys(s, args) })
	case "type":
		err = withApp(func(s state) error { return typeText(s, strings.Join(args, " ")) })
	case "status":
		err = withApp(func(s state) error { return printState(s) })
	case "stop":
		err = stop()
	default:
		err = errors.New(usage)
	}
	if err != nil {
		fail(err)
	}
}

func fail(err error) {
	fmt.Fprintln(os.Stderr, err)
	os.Exit(1)
}

func instanceName() string {
	if name := os.Getenv(nameEnv); name != "" {
		return filepath.Base(name)
	}
	return defaultName
}

func statePath() (string, error) {
	dir, err := os.UserCacheDir()
	if err != nil {
		return "", err
	}
	return filepath.Join(dir, stateDirName, instanceName()+stateSuffix), nil
}

func loadState() (state, error) {
	var s state
	path, err := statePath()
	if err != nil {
		return s, err
	}
	data, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return s, errors.New("no instance: run start first")
	}
	if err != nil {
		return s, err
	}
	return s, json.Unmarshal(data, &s)
}

func saveState(s state) error {
	path, err := statePath()
	if err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(path), privateDirPerm); err != nil {
		return err
	}
	data, err := json.Marshal(s)
	if err != nil {
		return err
	}
	return os.WriteFile(path, data, stateFilePerm)
}

func withApp(fn func(state) error) error {
	s, err := loadState()
	if err != nil {
		return err
	}
	if !alive(s.PID) {
		return fmt.Errorf("instance %d is not running: see %s", s.PID, s.Log)
	}
	return fn(s)
}

func alive(pid int) bool {
	return syscall.Kill(pid, 0) == nil
}

func start(args []string) error {
	flags := flag.NewFlagSet("start", flag.ContinueOnError)
	headless := flags.Bool("headless", false, "hide the window and fake the clipboard and dialogs")
	if err := flags.Parse(args); err != nil {
		return err
	}
	paths := flags.Args()
	if len(paths) == 0 {
		return errors.New("start needs a folder or file to open")
	}
	if s, err := loadState(); err == nil && alive(s.PID) {
		return fmt.Errorf("instance %d is running: stop it first", s.PID)
	}
	for i, p := range paths {
		abs, err := filepath.Abs(p)
		if err != nil {
			return err
		}
		paths[i] = abs
	}
	cache, err := statePath()
	if err != nil {
		return err
	}
	binary := filepath.Join(filepath.Dir(cache), binaryPrefix+instanceName())
	build := exec.Command("go", "build", "-tags", "e2e", "-o", binary, ".")
	build.Stdout, build.Stderr = os.Stderr, os.Stderr
	if err := build.Run(); err != nil {
		return fmt.Errorf("build the app: %w", err)
	}
	dir, err := os.MkdirTemp(runDirRoot, runDirPrefix)
	if err != nil {
		return err
	}
	s := state{Dir: dir, Socket: filepath.Join(dir, socketName), Log: filepath.Join(dir, logName)}
	for _, sub := range []string{runtimeDirName, userDirName} {
		if err := os.Mkdir(filepath.Join(dir, sub), privateDirPerm); err != nil {
			return err
		}
	}
	logFile, err := os.Create(s.Log)
	if err != nil {
		return err
	}
	defer logFile.Close()
	cmd := exec.Command(binary, paths...)
	cmd.Env = append(os.Environ(),
		"MYGO_AUTOMATION="+s.Socket,
		"MYGO_FRAME_STATS=all",
		"XDG_RUNTIME_DIR="+filepath.Join(dir, runtimeDirName),
		"EDITOR_E2E_USER_DATA="+filepath.Join(dir, userDirName),
	)
	if !*headless {
		cmd.Env = append(cmd.Env, "EDITOR_E2E_NATIVE=1")
	}
	cmd.Stdout, cmd.Stderr = logFile, logFile
	cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true}
	if err := cmd.Start(); err != nil {
		return err
	}
	s.PID = cmd.Process.Pid
	if err := cmd.Process.Release(); err != nil {
		return err
	}
	if err := saveState(s); err != nil {
		return err
	}
	if err := waitSocket(s); err != nil {
		return err
	}
	return printState(s)
}

func waitSocket(s state) error {
	deadline := time.Now().Add(startTimeout)
	for time.Now().Before(deadline) {
		if conn, err := net.Dial("unix", s.Socket); err == nil {
			return conn.Close()
		}
		if !alive(s.PID) {
			return fmt.Errorf("the app exited at start: see %s", s.Log)
		}
		time.Sleep(pollInterval)
	}
	return fmt.Errorf("the app did not listen on %s within %s: see %s", s.Socket, startTimeout, s.Log)
}

func printState(s state) error {
	fmt.Printf("pid %d\nsocket %s\nlog %s\n", s.PID, s.Socket, s.Log)
	return nil
}

func stop() error {
	s, err := loadState()
	if err != nil {
		return err
	}
	if alive(s.PID) {
		if err := syscall.Kill(s.PID, syscall.SIGTERM); err != nil {
			return err
		}
		deadline := time.Now().Add(stopTimeout)
		for alive(s.PID) && time.Now().Before(deadline) {
			time.Sleep(pollInterval)
		}
		if alive(s.PID) {
			if err := syscall.Kill(s.PID, syscall.SIGKILL); err != nil {
				return err
			}
		}
	}
	path, err := statePath()
	if err != nil {
		return err
	}
	if err := os.Remove(path); err != nil {
		return err
	}
	return os.RemoveAll(s.Dir)
}
