package uichecks

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path"
	"path/filepath"
	"regexp"
	"strings"
)

const (
	jsSpaceChars = `\t\n\v\f\r \x{00a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}\x{feff}`
	jsS          = `[` + jsSpaceChars + `]`
	jsDot        = `[^\n\r\x{2028}\x{2029}]`

	defaultSources    = "src/**/*.tsx"
	defaultStylesheet = "src/index.css"
)

func isJSSpace(r rune) bool {
	switch r {
	case '\t', '\n', '\v', '\f', '\r', ' ', 0x00a0, 0x1680, 0x2028, 0x2029, 0x202f, 0x205f, 0x3000, 0xfeff:
		return true
	}
	return r >= 0x2000 && r <= 0x200a
}

func jsTrim(s string) string { return strings.TrimFunc(s, isJSSpace) }

func orDefault(value, fallback string) string {
	if value == "" {
		return fallback
	}
	return value
}

func under(root, name string) string {
	if filepath.IsAbs(name) {
		return filepath.Clean(name)
	}
	return filepath.Join(root, filepath.FromSlash(name))
}

func relative(root, file string) string {
	rel, err := filepath.Rel(root, file)
	if err != nil {
		return filepath.ToSlash(file)
	}
	return filepath.ToSlash(rel)
}

type collector struct {
	root       string
	violations []Violation
}

func (c *collector) add(file string, line int, rule, detail string) {
	c.violations = append(c.violations, Violation{File: relative(c.root, file), Line: line, Rule: rule, Detail: detail})
}

func readText(file string) (string, error) {
	data, err := os.ReadFile(file)
	if err != nil {
		return "", err
	}
	return string(data), nil
}

func exists(file string) (bool, error) {
	_, err := os.Stat(file)
	if errors.Is(err, fs.ErrNotExist) {
		return false, nil
	}
	return err == nil, err
}

func lineAt(text string, index int) int { return strings.Count(text[:index], "\n") + 1 }

func window(lines []string, from, to int) []string {
	return lines[max(0, from):min(len(lines), to)]
}

func openingTagAt(lines []string, startLine, tagStart int) string {
	depth := 0
	quote := byte(0)
	for n := startLine; n < min(len(lines), startLine+60); n++ {
		l := lines[n]
		c := 0
		if n == startLine {
			c = tagStart
		}
		for ; c < len(l); c++ {
			ch := l[c]
			if quote != 0 {
				if ch == quote && (c == 0 || l[c-1] != '\\') {
					quote = 0
				}
				continue
			}
			switch {
			case ch == '"' || ch == '\'' || ch == '`':
				quote = ch
			case ch == '{':
				depth++
			case ch == '}':
				depth--
			case ch == '>' && depth == 0 && (c == 0 || l[c-1] != '='):
				return strings.Join(lines[startLine:n+1], "\n")
			}
		}
	}
	return strings.Join(window(lines, startLine, startLine+60), "\n")
}

func optOutNear(pattern *regexp.Regexp, lines []string, idx int) (string, bool) {
	for _, i := range []int{idx, idx - 1, idx - 2} {
		if i < 0 || i >= len(lines) {
			continue
		}
		if m := pattern.FindStringSubmatch(lines[i]); m != nil {
			return m[1], true
		}
	}
	return "", false
}

func sourceFiles(appRoot, pattern string) ([]string, error) {
	if strings.ContainsAny(pattern, "{}") || strings.Contains(pattern, "+(") || strings.Contains(pattern, "@(") || strings.Contains(pattern, "?(") || strings.Contains(pattern, "*(") {
		return nil, fmt.Errorf("uichecks: unsupported source pattern %q", pattern)
	}
	segments := strings.Split(path.Clean(pattern), "/")
	literal := 0
	for literal < len(segments)-1 && !strings.ContainsAny(segments[literal], "*?[(") {
		literal++
	}
	base := under(appRoot, strings.Join(segments[:literal], "/"))
	rest := segments[literal:]
	var files []string
	err := filepath.WalkDir(base, func(file string, entry fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if file == base {
			return nil
		}
		if strings.HasPrefix(entry.Name(), ".") {
			if entry.IsDir() {
				return filepath.SkipDir
			}
			return nil
		}
		if entry.IsDir() {
			return nil
		}
		matched, err := matchSegments(rest, strings.Split(relative(base, file), "/"))
		if matched {
			files = append(files, file)
		}
		return err
	})
	if err != nil {
		return nil, fmt.Errorf("uichecks: sources %q: %w", pattern, err)
	}
	if len(files) == 0 {
		return nil, fmt.Errorf("uichecks: sources %q match no file under %s", pattern, appRoot)
	}
	return files, nil
}

func matchSegments(pattern, parts []string) (bool, error) {
	if len(pattern) == 0 {
		return len(parts) == 0, nil
	}
	if pattern[0] == "**" {
		if len(pattern) == 1 {
			return len(parts) > 0, nil
		}
		for skip := 0; skip < len(parts); skip++ {
			matched, err := matchSegments(pattern[1:], parts[skip:])
			if matched || err != nil {
				return matched, err
			}
		}
		return false, nil
	}
	if len(parts) == 0 {
		return false, nil
	}
	matched, err := matchName(pattern[0], parts[0])
	if !matched || err != nil {
		return false, err
	}
	return matchSegments(pattern[1:], parts[1:])
}

func matchName(pattern, name string) (bool, error) {
	open := strings.Index(pattern, "!(")
	if open < 0 {
		return path.Match(pattern, name)
	}
	length := strings.Index(pattern[open:], ")")
	if length < 0 {
		return false, path.ErrBadPattern
	}
	prefix, inner, suffix := pattern[:open], pattern[open+2:open+length], pattern[open+length+1:]
	if strings.ContainsAny(prefix+suffix, "*?[(") {
		return false, path.ErrBadPattern
	}
	if len(name) < len(prefix)+len(suffix) || !strings.HasPrefix(name, prefix) || !strings.HasSuffix(name, suffix) {
		return false, nil
	}
	middle := name[len(prefix) : len(name)-len(suffix)]
	for _, alternative := range strings.Split(inner, "|") {
		excluded, err := path.Match(alternative, middle)
		if excluded || err != nil {
			return false, err
		}
	}
	return true, nil
}
