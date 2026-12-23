package uichecks

import (
	"bytes"
	"encoding/binary"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
)

var (
	specifier    = regexp.MustCompile(`(?:import|export)` + jsS + `+(?:[\w{}*,` + jsSpaceChars + `]+` + jsS + `+from` + jsS + `+)?['"]([^'"]+)['"]|require\(` + jsS + `*['"]([^'"]+)['"]` + jsS + `*\)|import\(` + jsS + `*['"]([^'"]+)['"]` + jsS + `*\)`)
	moduleName   = regexp.MustCompile(`\.tsx?$`)
	sha256Format = regexp.MustCompile(`(?im)^\s*objectformat\s*=\s*sha256\s*$`)
)

var errIndex = errors.New("uichecks: unreadable git index")

func gitDir(root string) (workTree, dir string, err error) {
	for current := root; ; current = filepath.Dir(current) {
		dot := filepath.Join(current, ".git")
		info, err := os.Stat(dot)
		if err == nil {
			if info.IsDir() {
				return current, dot, nil
			}
			text, err := readText(dot)
			if err != nil {
				return "", "", err
			}
			target, ok := strings.CutPrefix(strings.TrimSpace(text), "gitdir:")
			if !ok {
				return "", "", fmt.Errorf("uichecks: %s names no git directory", dot)
			}
			return current, under(current, strings.TrimSpace(target)), nil
		}
		if !errors.Is(err, fs.ErrNotExist) {
			return "", "", err
		}
		if filepath.Dir(current) == current {
			return "", "", fmt.Errorf("uichecks: %s is in no git work tree", root)
		}
	}
}

func rejectSHA256(dir string) error {
	common := dir
	text, err := readText(filepath.Join(dir, "commondir"))
	if err == nil {
		common = under(dir, strings.TrimSpace(text))
	} else if !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	config, err := readText(filepath.Join(common, "config"))
	if err != nil && !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	if sha256Format.MatchString(config) {
		return fmt.Errorf("%w: sha256 repositories are not read", errIndex)
	}
	return nil
}

type indexEntry struct {
	name string
	mode uint32
}

func readIndex(data []byte) ([]indexEntry, error) {
	const fixed, checksum = 62, 20
	if len(data) < 12+checksum || string(data[:4]) != "DIRC" {
		return nil, errIndex
	}
	version := binary.BigEndian.Uint32(data[4:8])
	if version < 2 || version > 4 {
		return nil, fmt.Errorf("%w: version %d", errIndex, version)
	}
	count := binary.BigEndian.Uint32(data[8:12])
	body := data[:len(data)-checksum]
	at := 12
	previous := ""
	var entries []indexEntry
	for n := uint32(0); n < count; n++ {
		start := at
		if at+fixed > len(body) {
			return nil, errIndex
		}
		mode := binary.BigEndian.Uint32(body[at+24 : at+28])
		flags := binary.BigEndian.Uint16(body[at+60 : at+62])
		at += fixed
		if version >= 3 && flags&0x4000 != 0 {
			at += 2
		}
		strip := 0
		if version == 4 {
			if at >= len(body) {
				return nil, errIndex
			}
			c := body[at]
			at++
			strip = int(c & 127)
			for c&128 != 0 {
				if at >= len(body) || strip > len(previous) {
					return nil, errIndex
				}
				c = body[at]
				at++
				strip = (strip+1)<<7 + int(c&127)
			}
			if strip > len(previous) {
				return nil, errIndex
			}
		}
		if at > len(body) {
			return nil, errIndex
		}
		length := bytes.IndexByte(body[at:], 0)
		if length < 0 {
			return nil, errIndex
		}
		name := string(body[at : at+length])
		at += length + 1
		if version == 4 {
			name = previous[:len(previous)-strip] + name
		} else {
			at = start + (at-1-start+8)/8*8
		}
		previous = name
		entries = append(entries, indexEntry{name, mode})
	}
	for at+8 <= len(body) {
		if string(body[at:at+4]) == "link" {
			return nil, fmt.Errorf("%w: split index", errIndex)
		}
		at += 8 + int(binary.BigEndian.Uint32(body[at+4:at+8]))
	}
	return entries, nil
}

func trackedFiles(root, src string) ([]string, error) {
	absolute, err := filepath.Abs(root)
	if err != nil {
		return nil, err
	}
	workTree, dir, err := gitDir(absolute)
	if err != nil {
		return nil, err
	}
	if err := rejectSHA256(dir); err != nil {
		return nil, err
	}
	data, err := os.ReadFile(filepath.Join(dir, "index"))
	if err != nil {
		return nil, err
	}
	entries, err := readIndex(data)
	if err != nil {
		return nil, err
	}
	prefix := ""
	if rel := relative(workTree, absolute); rel != "." {
		prefix = rel + "/"
	}
	wanted := path.Clean(filepath.ToSlash(src))
	var files []string
	for _, entry := range entries {
		name, inRoot := strings.CutPrefix(entry.name, prefix)
		if !inRoot {
			continue
		}
		inSrc := wanted == "." || name == wanted || strings.HasPrefix(name, wanted+"/")
		if entry.mode&0o170000 == 0o040000 && (inSrc || strings.HasPrefix(wanted+"/", name)) {
			return nil, fmt.Errorf("%w: sparse index hides %s", errIndex, name)
		}
		if !inSrc || entry.mode&0o170000 == 0o160000 || !moduleName.MatchString(name) || slices.Contains(files, name) {
			continue
		}
		present, err := exists(under(root, name))
		if err != nil {
			return nil, err
		}
		if present {
			files = append(files, name)
		}
	}
	return files, nil
}

func resolveSpecifier(files map[string]bool, importer, spec string) string {
	if !strings.HasPrefix(spec, ".") {
		return ""
	}
	base := path.Join(path.Dir(importer), spec)
	exact := base
	if strings.HasSuffix(spec, "/") {
		exact += "/"
	}
	for _, candidate := range []string{exact, exact + ".ts", exact + ".tsx", path.Join(base, "index.ts"), path.Join(base, "index.tsx")} {
		if files[candidate] {
			return candidate
		}
	}
	return ""
}

// OrphanModules finds the tracked TypeScript modules under Src that no entry imports, directly or
// through other modules. The tracked files come from the git index. An entry that is not one of those
// modules is an error, and so is a Src that holds none.
func OrphanModules(o OrphanOptions) (OrphanReport, error) {
	var report OrphanReport
	if len(o.Entries) == 0 {
		return report, errors.New("uichecks: OrphanModules needs entries")
	}
	root := orDefault(o.Root, ".")
	src := orDefault(o.Src, "src")
	files, err := trackedFiles(root, src)
	if err != nil {
		return report, err
	}
	if len(files) == 0 {
		return report, fmt.Errorf("uichecks: git tracks no module under %q of %s", src, root)
	}
	fileset := map[string]bool{}
	for _, file := range files {
		fileset[file] = true
	}
	imports := map[string][]string{}
	for _, file := range files {
		text, err := readText(under(root, file))
		if err != nil {
			return report, err
		}
		for _, m := range specifier.FindAllStringSubmatch(text, -1) {
			if target := resolveSpecifier(fileset, file, m[1]+m[2]+m[3]); target != "" && target != file {
				imports[file] = append(imports[file], target)
			}
		}
	}
	entry := map[string]bool{}
	var queue []string
	for _, name := range o.Entries {
		if !fileset[name] {
			return report, fmt.Errorf("uichecks: entry %s is not a tracked module under %q", name, src)
		}
		entry[name] = true
		queue = append(queue, name)
	}
	reachable := map[string]bool{}
	for len(queue) > 0 {
		current := queue[len(queue)-1]
		queue = queue[:len(queue)-1]
		if !reachable[current] {
			reachable[current] = true
			queue = append(queue, imports[current]...)
		}
	}
	orphans := map[string]bool{}
	report.Scanned = len(files)
	for _, file := range files {
		if entry[file] || strings.HasSuffix(file, ".d.ts") || reachable[file] {
			continue
		}
		orphans[file] = true
		if slices.Contains(o.Baseline, file) {
			report.Known = append(report.Known, file)
		} else {
			report.New = append(report.New, file)
		}
	}
	for _, file := range o.Baseline {
		if !orphans[file] && fileset[file] && !slices.Contains(report.NowReachable, file) {
			report.NowReachable = append(report.NowReachable, file)
		}
	}
	return report, nil
}
