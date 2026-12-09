//go:build darwin || linux

package textsearch

import (
	"fmt"
	"syscall"
)

type fileDescriptor int

func (fd fileDescriptor) Read(p []byte) (int, error) {
	for {
		n, err := syscall.Read(int(fd), p)
		if err == syscall.EINTR {
			continue
		}
		if n < 0 {
			n = 0
		}
		return n, err
	}
}

func readContent(p string, maxSize int64, buf []byte) ([]byte, error) {
	fd, err := openFile(p)
	if err != nil {
		return nil, err
	}
	defer syscall.Close(fd)
	var st syscall.Stat_t
	if err := syscall.Fstat(fd, &st); err != nil {
		return nil, err
	}
	if st.Mode&syscall.S_IFMT != syscall.S_IFREG || st.Size > maxSize {
		return nil, fmt.Errorf("textsearch: %s is not a regular file within %d bytes", p, maxSize)
	}
	return readInto(fileDescriptor(fd), p, buf, int(st.Size))
}

func openFile(p string) (int, error) {
	for {
		fd, err := syscall.Open(p, syscall.O_RDONLY|syscall.O_CLOEXEC, 0)
		if err != syscall.EINTR {
			return fd, err
		}
	}
}
