package git

import (
	"bufio"
	"context"
	"os"
	"path/filepath"
	"strings"
	"syscall"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/shellcmd"
)

const (
	editorRequestPipe = "request"
	editorReplyPipe   = "reply"
	editorPipeMode    = 0o600
	editorDirPattern  = "editor-commit-message-"
	editorReply       = "done\n"
)

func withEditor(ctx context.Context, edit func(path string) bool, run func(env []string) error) error {
	dir, err := os.MkdirTemp("", editorDirPattern)
	if err != nil {
		return err
	}
	defer os.RemoveAll(dir)
	request, reply := filepath.Join(dir, editorRequestPipe), filepath.Join(dir, editorReplyPipe)
	for _, p := range []string{request, reply} {
		if err := syscall.Mkfifo(p, editorPipeMode); err != nil {
			return err
		}
	}
	requests, err := os.OpenFile(request, os.O_RDWR, 0)
	if err != nil {
		return err
	}
	served := make(chan struct{})
	applog.Go(func() {
		defer close(served)
		line, err := bufio.NewReader(requests).ReadString('\n')
		path := strings.TrimSuffix(line, "\n")
		if err != nil || path == "" {
			return
		}
		edit(path)
		if ctx.Err() != nil {
			return
		}
		if f, err := os.OpenFile(reply, os.O_WRONLY|syscall.O_NONBLOCK, 0); err == nil {
			_, _ = f.WriteString(editorReply)
			_ = f.Close()
		}
	})
	script := "printf '%s\\n' \"$1\" > " + shellcmd.Quote(request) + "; read -r answer < " + shellcmd.Quote(reply) + "; :"
	err = run([]string{"GIT_EDITOR=" + script})
	_, _ = requests.WriteString("\n")
	<-served
	_ = requests.Close()
	return err
}
