package main

import (
	"crypto/rand"
	"crypto/sha256"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path"
	"path/filepath"
	"strings"
)

// tree is the folder of the settings file. Nothing in it is read or written through a link: every part of a
// configured path is a real folder or a plain file, and os.Root keeps each operation inside the folder.
type tree struct {
	root *os.Root
	dir  string
}

func openTree(dir string) (tree, error) {
	canon, err := filepath.EvalSymlinks(dir)
	if err != nil {
		return tree{}, err
	}
	root, err := os.OpenRoot(canon)
	return tree{root, canon}, err
}

func clean(name string) string { return path.Clean(filepath.ToSlash(filepath.FromSlash(name))) }

// check refuses a link, or anything else that is neither a folder nor a plain file, anywhere along name. What is
// not there yet is fine.
func (t tree) check(name string) error {
	parts := strings.Split(clean(name), "/")
	for n := range parts {
		so := path.Join(parts[:n+1]...)
		info, err := t.root.Lstat(so)
		if errors.Is(err, fs.ErrNotExist) {
			return nil
		}
		if err != nil {
			return err
		}
		if !info.IsDir() && (n < len(parts)-1 || !info.Mode().IsRegular()) {
			return fmt.Errorf("%s is a link or not a plain file", so)
		}
	}
	return nil
}

// path is where name is, for a tool that takes a path.
func (t tree) path(name string) (string, error) {
	return filepath.Join(t.dir, filepath.FromSlash(clean(name))), t.check(name)
}

func (t tree) open(name string) (*os.File, error) {
	if err := t.check(name); err != nil {
		return nil, err
	}
	return t.root.Open(clean(name))
}

func (t tree) read(name string) ([]byte, error) {
	file, err := t.open(name)
	if err != nil {
		return nil, err
	}
	defer file.Close()
	return io.ReadAll(file)
}

func (t tree) remove(name string) error {
	if err := t.check(name); err != nil {
		return err
	}
	return t.root.RemoveAll(clean(name))
}

func (t tree) mkdir(name string) error {
	if err := t.check(name); err != nil {
		return err
	}
	return t.root.MkdirAll(clean(name), 0o755)
}

func (t tree) write(name string, content io.Reader, sum string, mode fs.FileMode) error {
	if err := t.check(name); err != nil {
		return err
	}
	return writeIn(t.root, clean(name), content, sum, mode)
}

func (t tree) copyFile(from, to string, mode fs.FileMode) error {
	file, err := t.open(from)
	if err != nil {
		return err
	}
	defer file.Close()
	return t.write(to, file, "", mode)
}

// copyAll copies a file, or a folder of plain files.
func (t tree) copyAll(from, to string) error {
	if err := t.check(from); err != nil {
		return err
	}
	return fs.WalkDir(t.root.FS(), clean(from), func(at string, item fs.DirEntry, err error) error {
		if err != nil || item.IsDir() {
			return err
		}
		if !item.Type().IsRegular() {
			return fmt.Errorf("%s is not a plain file", at)
		}
		return t.copyFile(at, path.Join(clean(to), strings.TrimPrefix(at, clean(from))), 0o644)
	})
}

// write puts a file outside the settings folder: the download cache and temporary folders.
func write(to string, content io.Reader, sum string, mode fs.FileMode) error {
	if err := os.MkdirAll(filepath.Dir(to), 0o755); err != nil {
		return err
	}
	root, err := os.OpenRoot(filepath.Dir(to))
	if err != nil {
		return err
	}
	defer root.Close()
	return writeIn(root, filepath.Base(to), content, sum, mode)
}

// writeIn puts a file in place only once it is whole and, when sum is given, is the file that was asked for.
func writeIn(root *os.Root, to string, content io.Reader, sum string, mode fs.FileMode) error {
	if err := root.MkdirAll(path.Dir(to), 0o755); err != nil {
		return err
	}
	name := path.Join(path.Dir(to), ".right-stage-"+rand.Text())
	part, err := root.OpenFile(name, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600)
	if err != nil {
		return err
	}
	defer root.Remove(name)
	seen := sha256.New()
	size, err := io.Copy(io.MultiWriter(part, seen), io.LimitReader(content, largest+1))
	if err = errors.Join(err, part.Close()); err != nil {
		return err
	}
	if size > largest {
		return errors.New("is larger than 1 GiB")
	}
	if got := fmt.Sprintf("%x", seen.Sum(nil)); sum != "" && got != sum {
		return fmt.Errorf("has the SHA-256 %s, %w %s", got, errNotPinned, sum)
	}
	return errors.Join(root.Chmod(name, mode), root.Rename(name, to))
}
