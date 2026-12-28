package direct

import (
	"archive/tar"
	"archive/zip"
	"cmp"
	"compress/flate"
	"compress/gzip"
	_ "embed"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"time"

	r2upload "github.com/bogusyogi/rightkit/r2-upload"
	"github.com/bogusyogi/rightkit/r2-upload/sign"
)

// Job makes one release. Native holds a folder for each target, with the built and signed programs in it.
type Job struct {
	Config                       *Config
	Version, Commit, Native, Out string
	// Tests have no certificate and no Windows, so they give these.
	checkWindows, checkMac func(program string) error
	catalog                func(manifest, catalog string) (fingerprint string, err error)
}

// Make writes everything but the signature that Macs and Linux check, which needs the key on the Mac. Out appears only when it is whole.
func (j *Job) Make() (err error) {
	if !release.MatchString(j.Version) || !commitID.MatchString(j.Commit) {
		return errors.New("a release needs a version such as 1.2.3 and a full commit")
	}
	if j.catalog == nil {
		if runtime.GOOS != "windows" {
			return errors.New("the manifest's catalog is signed on Windows, so make runs there")
		}
		j.checkWindows, j.checkMac = sign.CheckWindowsFile, func(program string) error { return signedByTeam(program, j.Config.Installer.MacosTeamID) }
		j.catalog = signCatalog
	}
	if _, err := os.Lstat(j.Out); !errors.Is(err, fs.ErrNotExist) {
		return cmp.Or(err, fmt.Errorf("%s exists already", j.Out))
	}
	for _, target := range j.Config.targets() {
		if err := j.checkNative(target); err != nil {
			return fmt.Errorf("%s: %w", target, err)
		}
	}
	work, err := os.MkdirTemp(filepath.Dir(j.Out), ".right-direct-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(work)
	var archives []packed
	for _, target := range j.Config.targets() {
		name := j.Config.archive(j.Version, target)
		if err := writeArchive(filepath.Join(work, name), filepath.Join(j.Native, target), j.Config.Targets[target]); err != nil {
			return fmt.Errorf("%s: %w", target, err)
		}
		content, err := os.ReadFile(filepath.Join(work, name))
		if err != nil {
			return err
		}
		archives = append(archives, packed{target, name, sum(content), len(content)})
	}
	now := time.Now()
	if err := j.writeManifest(work, archives, func(string) moments { return moments{now, now, now} }); err != nil {
		return err
	}
	fingerprint, err := j.catalog(filepath.Join(work, manifestName), filepath.Join(work, catalogName))
	if err != nil {
		return err
	}
	if err := j.Config.writeInstallers(work, fingerprint); err != nil {
		return err
	}
	return os.Rename(work, j.Out)
}

func (j *Job) checkNative(target string) error {
	folder := filepath.Join(j.Native, target)
	program := filepath.Join(folder, filepath.FromSlash(j.Config.Targets[target]))
	info, err := os.Lstat(program)
	if err != nil {
		return err
	}
	if !info.Mode().IsRegular() {
		return fmt.Errorf("%s is not a file", program)
	}
	switch {
	case strings.HasPrefix(target, "windows-"):
		err = j.checkWindows(program)
	case strings.HasPrefix(target, "macos-"):
		err = j.checkMac(program)
	}
	if err != nil {
		return err
	}
	return r2upload.CheckFolderHasNoQACode(folder)
}

// writeArchive packs a folder the way released archives always were: a zip with "./" before each name, or a tar.gz without it.
// Nothing in them depends on the clock or on the machine, except a program's own bytes.
func writeArchive(out, folder, program string) (err error) {
	file, err := os.OpenFile(out, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o644)
	if err != nil {
		return err
	}
	defer func() { err = errors.Join(err, file.Close()) }()
	var add func(name string, mode fs.FileMode, content []byte) error
	var finish func() error
	if strings.HasSuffix(out, ".zip") {
		z := zip.NewWriter(file)
		z.RegisterCompressor(zip.Deflate, func(w io.Writer) (io.WriteCloser, error) { return flate.NewWriter(w, flate.BestCompression) })
		add = func(name string, mode fs.FileMode, content []byte) error {
			header := &zip.FileHeader{Name: "./" + name, Modified: time.Date(1980, 1, 1, 0, 0, 0, 0, time.UTC)}
			header.SetMode(mode)
			if !mode.IsDir() {
				header.Method = zip.Deflate
			}
			w, err := z.CreateHeader(header)
			if err == nil {
				_, err = w.Write(content)
			}
			return err
		}
		finish = z.Close
	} else {
		g, _ := gzip.NewWriterLevel(file, gzip.BestCompression)
		t := tar.NewWriter(g)
		add = func(name string, mode fs.FileMode, content []byte) error {
			header := &tar.Header{Name: name, Mode: int64(mode.Perm()), Size: int64(len(content)), ModTime: time.Unix(0, 0), Typeflag: tar.TypeReg}
			if mode.IsDir() {
				header.Typeflag = tar.TypeDir
			}
			err := t.WriteHeader(header)
			if err == nil {
				_, err = t.Write(content)
			}
			return err
		}
		finish = func() error { return errors.Join(t.Close(), g.Close()) }
	}
	err = filepath.WalkDir(folder, func(path string, entry fs.DirEntry, err error) error {
		if err != nil || path == folder {
			return err
		}
		name, err := filepath.Rel(folder, path)
		if err != nil {
			return err
		}
		name = filepath.ToSlash(name)
		if entry.IsDir() {
			return add(name+"/", fs.ModeDir|0o755, nil)
		}
		if !entry.Type().IsRegular() {
			return fmt.Errorf("%s is not a file or a folder", name)
		}
		content, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		mode := fs.FileMode(0o644)
		if name == program || strings.HasPrefix(name, "bin/") {
			mode = 0o755
		}
		return add(name, mode, content)
	})
	return errors.Join(err, finish())
}

//go:embed templates/catalog.ps1
var catalogScript []byte

// signCatalog makes the Windows catalog of the manifest, signs it, and gives the fingerprint of the certificate that did.
func signCatalog(manifest, catalog string) (string, error) {
	folder, err := os.MkdirTemp("", "right-direct-")
	if err != nil {
		return "", err
	}
	defer os.RemoveAll(folder)
	script := filepath.Join(folder, "catalog.ps1")
	if err := os.WriteFile(script, catalogScript, 0o600); err != nil {
		return "", err
	}
	powershell := func(what string) (string, error) {
		return sign.Run(sign.Quick, "powershell", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", script, what, manifest, catalog)
	}
	if _, err := powershell("make"); err != nil {
		return "", err
	}
	if err := sign.WindowsFile(catalog); err != nil {
		return "", err
	}
	text, err := powershell("read")
	if err != nil {
		return "", err
	}
	var seen struct{ Catalog, Signature, Subject, Fingerprint string }
	if err := json.Unmarshal([]byte(text), &seen); err != nil {
		return "", fmt.Errorf("Windows said nothing useful about the catalog: %w", err)
	}
	if seen.Catalog != "Valid" || seen.Signature != "Valid" || seen.Subject != publisher || !fingerprint.MatchString(seen.Fingerprint) {
		return "", fmt.Errorf("Windows does not accept the catalog: %+v", seen)
	}
	return seen.Fingerprint, nil
}
