// Package ownerpath compares the path of the owner's data with a tester's folder as text. Nothing here asks the disk:
// QA never opens, lists, resolves or stats the owner's data (Adrian, 2 January 2027).
package ownerpath

import (
	"errors"
	"path/filepath"
	"regexp"
	"runtime"
	"strings"
)

// shortName is a Windows 8.3 name, a second name of the same folder.
var shortName = regexp.MustCompile(`~[0-9]`)

// Plain is the one spelling of an owner root, made without the disk. A path
// that could name a folder in a second way is refused, because only the disk
// could say which folder it is.
func Plain(path string) (string, error) {
	refused := errors.New("an owner data root is not a plain absolute path")
	if !filepath.IsAbs(path) || filepath.Clean(path) != path || filepath.Dir(path) == path {
		return "", refused
	}
	if runtime.GOOS == "windows" {
		// A share, a device path, an 8.3 name, a stream, or an ending Windows drops.
		if volume := filepath.VolumeName(path); len(volume) != 2 || volume[1] != ':' || strings.Contains(path[2:], ":") {
			return "", refused
		}
		for _, part := range strings.Split(path[3:], `\`) {
			if strings.TrimRight(part, ". ") != part || shortName.MatchString(part) {
				return "", refused
			}
		}
	}
	return Fold(path), nil
}

// Fold folds case where the disk does, and the Mac's two fixed spellings of its system folders.
func Fold(path string) string {
	if runtime.GOOS != "darwin" && runtime.GOOS != "windows" {
		return path
	}
	path = strings.ToLower(path)
	if runtime.GOOS == "darwin" {
		if rest, ok := strings.CutPrefix(path, "/system/volumes/data/"); ok {
			path = "/" + rest
		}
		for _, name := range []string{"var", "tmp", "etc"} {
			if path == "/private/"+name || strings.HasPrefix(path, "/private/"+name+"/") {
				return strings.TrimPrefix(path, "/private")
			}
		}
	}
	return path
}

// Real spells path through the folders that macOS's own links /var, /tmp & /etc lead to. Plain has taken it.
func Real(path string) string {
	if runtime.GOOS == "darwin" {
		for _, name := range []string{"var", "tmp", "etc"} {
			if path == "/"+name || strings.HasPrefix(path, "/"+name+"/") {
				return "/private" + path
			}
		}
	}
	return path
}

// Overlaps reports whether scratch holds one of owners or lies under it. All are spelled by Fold.
func Overlaps(scratch string, owners []string) bool {
	const sep = string(filepath.Separator)
	for _, owner := range owners {
		if strings.HasPrefix(owner+sep, scratch+sep) || strings.HasPrefix(scratch+sep, owner+sep) {
			return true
		}
	}
	return false
}
