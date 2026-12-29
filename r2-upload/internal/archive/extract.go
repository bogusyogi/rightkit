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

// Zip extracts regular files under private, collision-free names.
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
		err = save(dir, i, entry.Name, body)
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
			if err := save(dir, i, header.Name, archive); err != nil {
				return err
			}
		}
	}
	out.Close()
	return os.Remove(inner)
}

// save writes an archive entry under a name of our own, so no entry can write outside the folder.
func save(dir string, index int, name string, body io.Reader) error {
	base := filepath.Base(filepath.FromSlash(strings.ReplaceAll(name, `\`, "/")))
	out, err := os.OpenFile(filepath.Join(dir, fmt.Sprintf("%d-%s", index, strings.NewReplacer(":", "_", "/", "_").Replace(base))), os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0o600)
	if err != nil {
		return err
	}
	_, err = io.Copy(out, body)
	return errors.Join(err, out.Close())
}
