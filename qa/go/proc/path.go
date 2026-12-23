//go:build windows || linux || darwin

package proc

import (
	"runtime"
	"strings"
	"unicode"
)

// NormalizedPath makes two spellings of a path comparable.
func NormalizedPath(path string) string {
	if runtime.GOOS == "windows" {
		return ASCIILower(strings.ReplaceAll(path, "/", "\\"))
	}
	return path
}

// ASCIILower lowers ASCII letters only.
func ASCIILower(s string) string {
	b := []byte(s)
	for i, c := range b {
		if 'A' <= c && c <= 'Z' {
			b[i] = c + ('a' - 'A')
		}
	}
	return string(b)
}

// ProgramOf is the normalized program path of a command line.
func ProgramOf(line string) string {
	line = strings.TrimLeftFunc(line, unicode.IsSpace)
	var program string
	if rest, ok := strings.CutPrefix(line, "\""); ok {
		program, _, _ = strings.Cut(rest, "\"")
	} else {
		program, _, _ = strings.Cut(line, " ")
	}
	return NormalizedPath(program)
}
