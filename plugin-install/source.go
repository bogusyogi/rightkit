package plugininstall

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path"
	"path/filepath"
	"strings"
)

// bundleSource is the folder a bundle is assembled from. Nothing is read through a link in it, and os.Root keeps
// every read inside the folder.
type bundleSource struct{ root *os.Root }

func openBundleSource(dir string) (bundleSource, error) {
	canon, err := filepath.EvalSymlinks(dir)
	if err != nil {
		return bundleSource{}, fmt.Errorf("plugin-install: source directory: %w", err)
	}
	root, err := os.OpenRoot(canon)
	return bundleSource{root}, err
}

// lstat describes a clean slash path whose every part is a real folder or a plain file.
func (s bundleSource) lstat(rel string) (fs.FileInfo, error) {
	parts := strings.Split(rel, "/")
	for n := range parts {
		so := path.Join(parts[:n+1]...)
		info, err := s.root.Lstat(so)
		if err != nil {
			return nil, err
		}
		if !info.IsDir() && (n < len(parts)-1 || !info.Mode().IsRegular()) {
			return nil, fmt.Errorf("plugin-install: %s is a link or not a regular file", so)
		}
		if n == len(parts)-1 {
			return info, nil
		}
	}
	return nil, errors.New("plugin-install: empty path")
}

func (s bundleSource) read(rel string) ([]byte, error) {
	file, err := s.open(rel)
	if err != nil {
		return nil, err
	}
	defer file.Close()
	return io.ReadAll(file)
}

func (s bundleSource) open(rel string) (*os.File, error) {
	info, err := s.lstat(rel)
	if err != nil {
		return nil, err
	}
	if info.IsDir() {
		return nil, fmt.Errorf("plugin-install: %s is a folder, not a file", rel)
	}
	return s.root.Open(rel)
}

func (s bundleSource) readJSON(rel string) (map[string]any, error) {
	raw, err := s.read(rel)
	if err != nil {
		return nil, err
	}
	var doc map[string]any
	if err := json.Unmarshal(raw, &doc); err != nil || doc == nil {
		return nil, fmt.Errorf("plugin-install: %s is not a JSON object", rel)
	}
	return doc, nil
}

func (s bundleSource) copyFile(rel, dst string, execBit bool) error {
	in, err := s.open(rel)
	if err != nil {
		return err
	}
	defer in.Close()
	mode := os.FileMode(0o644)
	if execBit {
		mode = 0o755
	}
	if err := os.MkdirAll(filepath.Dir(dst), 0o755); err != nil {
		return err
	}
	out, err := os.OpenFile(dst, os.O_WRONLY|os.O_CREATE|os.O_TRUNC, mode)
	if err != nil {
		return err
	}
	_, err = io.Copy(out, in)
	return errors.Join(err, out.Close())
}

func (s bundleSource) copyTree(src, dst string, excludes, suffixes []string) error {
	return fs.WalkDir(s.root.FS(), src, func(p string, d fs.DirEntry, walkErr error) error {
		if walkErr != nil {
			return walkErr
		}
		slash := "."
		if p != src {
			slash = strings.TrimPrefix(p, src+"/")
		}
		if slash != "." && bundleExcluded(slash, excludes, suffixes) {
			if d.IsDir() {
				return fs.SkipDir
			}
			return nil
		}
		target := filepath.Join(dst, filepath.FromSlash(slash))
		switch {
		case d.IsDir():
			return os.MkdirAll(target, 0o755)
		case d.Type().IsRegular():
			execBit := false
			if fi, err := d.Info(); err == nil && fi.Mode()&0o111 != 0 {
				execBit = true
			}
			return s.copyFile(p, target, execBit)
		default:
			return fmt.Errorf("plugin-install: %s is a link or not a regular file", p)
		}
	})
}
