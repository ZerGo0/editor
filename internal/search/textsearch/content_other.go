//go:build !darwin && !linux

package textsearch

func readContent(p string, maxSize int64, buf []byte) ([]byte, error) {
	data, _, err := readFile(p, maxSize, buf)
	return data, err
}
