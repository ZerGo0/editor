package git

import (
	"context"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"unicode"
)

const (
	cloneSuffix      = ".git"
	cloneDefaultName = "repository"

	cloneSuffixLimit = 20
)

var (
	ErrNoCloneURL  = errors.New("Enter a repository URL.")
	ErrBadCloneURL = errors.New("This is not a valid repository URL.")
)

func CheckCloneURL(u string) error {
	switch {
	case u == "":
		return ErrNoCloneURL
	case strings.HasPrefix(u, "-") || strings.IndexFunc(u, func(r rune) bool { return unicode.IsSpace(r) || unicode.IsControl(r) }) >= 0:
		return ErrBadCloneURL
	}
	return nil
}

func CloneDirName(u string) string {
	u = strings.TrimRight(u, "/")
	u = strings.TrimSuffix(u, cloneSuffix)
	if i := strings.LastIndexAny(u, "/:\\"); i >= 0 {
		u = u[i+1:]
	}
	if u == "" || u == "." || u == ".." {
		return cloneDefaultName
	}
	return u
}

func FreeCloneDir(parent, name string) string {
	dir := filepath.Join(parent, name)
	for count := 1; count < cloneSuffixLimit; count++ {
		if _, err := os.Lstat(dir); err != nil {
			break
		}
		dir = filepath.Join(parent, fmt.Sprintf("%s-%d", name, count))
	}
	return dir
}

func Clone(ctx context.Context, u, dest string, recursive bool, progress func(string)) error {
	if err := CheckCloneURL(u); err != nil {
		return err
	}
	if !filepath.IsAbs(dest) {
		return errors.New("git clone: destination must be an absolute path")
	}
	args := append([]string{"clone"}, progressArgs(progress)...)
	if recursive {
		args = append(args, "--recursive")
	}
	args = append(args, "--", u, dest)
	_, err := execGit(ctx, filepath.Dir(dest), call{progress: progress}, args...)
	return err
}
