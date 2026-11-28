package list

import (
	"strconv"
	"strings"
)

const accessSeparator = ", "

func AccessName(it Item) string {
	parts := make([]string, 0, 5)
	if it.Label != "" {
		parts = append(parts, it.Label)
	}
	for _, s := range []string{it.Git.Name(), it.Description, it.Aside} {
		if s != "" && !strings.Contains(it.Label, s) {
			parts = append(parts, s)
		}
	}
	if it.Count > 0 {
		parts = append(parts, strconv.Itoa(it.Count))
	}
	return strings.Join(parts, accessSeparator)
}
