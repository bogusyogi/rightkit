// Package archive extracts release containers for inspection without trusting entry paths.
package archive

import (
	"archive/tar"
	"archive/zip"
	"compress/gzip"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"
)

// Zip extracts regular files.
func Zip(file io.ReaderAt, size int64, dir string) error {
	archive, err := zip.NewReader(file, size)
	if err != nil {
		return err
	}
	for i, entry := range archive.File {
		if !entry.Mode().IsRegular() {
			continue
		}
		body, err := entry.Open()
		if err != nil {
			return err
		}
		err = save(dir, i, entry.Name, entry.Mode(), body)
		body.Close()
		if err != nil {
			return err
		}
	}
	return nil
}

// Gzip unpacks a .tar.gz, or the one file of a plain .gz.
func Gzip(file io.Reader, dir string) error {
	plain, err := gzip.NewReader(file)
	if err != nil {
		return err
	}
	inner := filepath.Join(dir, "inner")
	out, err := os.Create(inner)
	if err != nil {
		return err
	}
	defer out.Close()
	if _, err := io.Copy(out, plain); err != nil {
		return err
	}
	if _, err := out.Seek(0, io.SeekStart); err != nil {
		return err
	}
	archive := tar.NewReader(out)
	for i := 0; ; i++ {
		header, err := archive.Next()
		if errors.Is(err, io.EOF) {
			break
		}
		if err != nil {
			if i == 0 {
				return nil // not a tar: the one file inside is scanned as it is
			}
			return err
		}
		if header.Typeflag == tar.TypeReg {
			if err := save(dir, i, header.Name, header.FileInfo().Mode(), archive); err != nil {
				return err
			}
		}
	}
	out.Close()
	return os.Remove(inner)
}

// save writes an entry in its folder, as an app's signature covers the files there, or under a name of our own if it has no place inside.
func save(dir string, index int, name string, mode os.FileMode, body io.Reader) error {
	root, err := os.OpenRoot(dir)
	if err != nil {
		return err
	}
	defer root.Close()
	name = filepath.FromSlash(strings.NewReplacer(":", "_", `\`, "/").Replace(name))
	for _, at := range []string{name, fmt.Sprintf("%d-%s", index, filepath.Base(name))} {
		var out *os.File
		_ = root.MkdirAll(filepath.Dir(at), 0o700) // without its folder the file cannot be made either
		if out, err = root.OpenFile(at, os.O_CREATE|os.O_EXCL|os.O_WRONLY, mode.Perm()|0o600); err == nil {
			_, err = io.Copy(out, body)
			return errors.Join(err, out.Close())
		}
	}
	return err
}
