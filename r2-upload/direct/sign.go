package direct

import (
	"archive/tar"
	"compress/gzip"
	"crypto/ecdsa"
	"crypto/rand"
	"crypto/sha256"
	"crypto/x509"
	"encoding/json"
	"encoding/pem"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strings"

	"github.com/bogusyogi/rightkit/r2-upload/sign"
)

// Sign checks every file of a release that Make wrote and adds the signature that Macs and Linux check. The private key, a PEM, comes from
// key; no part of it is written or named in an error.
func Sign(config *Config, folder string, key io.Reader) error {
	if runtime.GOOS != "darwin" {
		return errors.New("sign checks the Mac programs with codesign, so it runs on a Mac")
	}
	return signRelease(config, folder, key, sign.CheckMacProgram)
}

func signRelease(config *Config, folder string, key io.Reader, checkMac func(program string) error) error {
	private, err := readKey(key, config.Installer.PosixSigners)
	if err != nil {
		return err
	}
	manifest, err := checkRelease(config, folder, checkMac)
	if err != nil {
		return err
	}
	hash := sha256.Sum256(manifest)
	signature, err := ecdsa.SignASN1(rand.Reader, private, hash[:])
	if err != nil {
		return err
	}
	if !ecdsa.VerifyASN1(&private.PublicKey, hash[:], signature) {
		return errors.New("the new signature does not fit the manifest")
	}
	return os.WriteFile(filepath.Join(folder, signatureName), signature, 0o644)
}

// readKey refuses a key whose public half the installers do not hold: they would refuse everything it signs.
func readKey(from io.Reader, signers []signer) (*ecdsa.PrivateKey, error) {
	text, err := io.ReadAll(io.LimitReader(from, 1<<16))
	if err != nil {
		return nil, errors.New("the key could not be read")
	}
	block, _ := pem.Decode(text)
	if block == nil {
		return nil, errors.New("no private key in PEM form came in")
	}
	private, err := x509.ParseECPrivateKey(block.Bytes)
	if err != nil {
		any, _ := x509.ParsePKCS8PrivateKey(block.Bytes)
		private, _ = any.(*ecdsa.PrivateKey)
	}
	if private == nil {
		return nil, errors.New("what came in is not an ECDSA private key")
	}
	for _, s := range signers {
		if public, err := s.key(); err == nil && public.Equal(&private.PublicKey) {
			return private, nil
		}
	}
	return nil, errors.New("the key is none of installer.posixSigners, so no installer would accept what it signs")
}

// checkRelease makes sure the folder holds the release that Make made and nothing else, and gives the manifest.
func checkRelease(config *Config, folder string, checkMac func(program string) error) ([]byte, error) {
	var manifest struct {
		Product, Version, ChecksumsSha256 string
		Assets                            []struct{ Target, Name, Sha256 string }
	}
	text, err := os.ReadFile(filepath.Join(folder, manifestName))
	if err != nil {
		return nil, err
	}
	if err := json.Unmarshal(text, &manifest); err != nil {
		return nil, fmt.Errorf("%s: %w", manifestName, err)
	}
	var checksums struct{ Assets map[string]string }
	list, err := os.ReadFile(filepath.Join(folder, checksumsName))
	if err = errors.Join(err, json.Unmarshal(list, &checksums)); err != nil || sum(list) != manifest.ChecksumsSha256 {
		return nil, errors.Join(fmt.Errorf("%s is not the one the manifest names", checksumsName), err)
	}
	expected := []string{manifestName, checksumsName, catalogName, "install.sh", "install.ps1"}
	var targets []string
	for _, a := range manifest.Assets {
		if a.Name != config.archive(manifest.Version, a.Target) {
			return nil, fmt.Errorf("the manifest has %q for %s", a.Name, a.Target)
		}
		targets = append(targets, a.Target)
		for _, name := range []string{a.Name, "provenance-" + a.Target + ".intoto.jsonl", "sbom-" + a.Target + ".cdx.json"} {
			content, err := os.ReadFile(filepath.Join(folder, name))
			if err != nil {
				return nil, err
			}
			if sum(content) != checksums.Assets[name] {
				return nil, fmt.Errorf("%s is not the file that %s names", name, checksumsName)
			}
			if name == a.Name && sum(content) != a.Sha256 { // the installers go by this one
				return nil, fmt.Errorf("%s is not the file that %s names", name, manifestName)
			}
			expected = append(expected, name)
		}
	}
	if manifest.Product != config.Product || !slices.Equal(targets, config.targets()) || len(checksums.Assets) != 3*len(targets) {
		return nil, fmt.Errorf("the manifest is of %s for %v, not of %s for %v", manifest.Product, targets, config.Product, config.targets())
	}
	entries, err := os.ReadDir(folder)
	if err != nil {
		return nil, err
	}
	for _, entry := range entries {
		if n := slices.Index(expected, entry.Name()); n >= 0 {
			expected = slices.Delete(expected, n, n+1)
		} else if entry.Name() != signatureName { // from an earlier run
			return nil, fmt.Errorf("%s does not belong to the release", entry.Name())
		}
	}
	if len(expected) > 0 {
		return nil, fmt.Errorf("the release has no %s", strings.Join(expected, ", "))
	}
	for _, target := range targets {
		if strings.HasPrefix(target, "macos-") {
			if err := checkPacked(filepath.Join(folder, config.archive(manifest.Version, target)), config.Targets[target], checkMac); err != nil {
				return nil, fmt.Errorf("%s: %w", target, err)
			}
		}
	}
	return text, nil
}

// checkPacked checks the program as people will get it, out of its archive.
func checkPacked(archive, program string, check func(program string) error) error {
	file, err := os.Open(archive)
	if err != nil {
		return err
	}
	defer file.Close()
	unzipped, err := gzip.NewReader(file)
	if err != nil {
		return err
	}
	folder, err := os.MkdirTemp("", "right-direct-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(folder)
	for files := tar.NewReader(unzipped); ; {
		header, err := files.Next()
		if err != nil {
			return fmt.Errorf("looking for %s: %w", program, err)
		}
		if header.Name != program {
			continue
		}
		content, err := io.ReadAll(files)
		if err != nil {
			return err
		}
		out := filepath.Join(folder, filepath.Base(program))
		if err := os.WriteFile(out, content, 0o755); err != nil {
			return err
		}
		return check(out)
	}
}
