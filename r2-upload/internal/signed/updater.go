package signed

import (
	"bytes"
	"crypto/ed25519"
	"encoding/base64"
	"errors"
	"io"
	"os"
	"regexp"
	"strings"

	"golang.org/x/crypto/blake2b"
)

// publicKeyText is how Tauri writes a public key into an app: base64 of a file that starts "untrusted comment".
var publicKeyText = regexp.MustCompile(`dW50cnVzdGVkIGNvbW1lbnQ6[A-Za-z0-9+/]+={0,2}`)

// UpdaterKeys finds the public keys an app's main program was built with.
func UpdaterKeys(program string) (map[[8]byte]ed25519.PublicKey, error) {
	content, err := os.ReadFile(program)
	if err != nil {
		return nil, err
	}
	keys := map[[8]byte]ed25519.PublicKey{}
	for _, text := range publicKeyText.FindAll(content, -1) {
		// Other text can follow the key in the program with nothing between, so decode whole groups and read the second line.
		file := make([]byte, len(text))
		n, _ := base64.StdEncoding.Decode(file, text[:len(text)/4*4])
		lines := strings.Split(string(file[:n]), "\n")
		if len(lines) < 2 || len(lines[1]) < 56 {
			continue
		}
		raw, err := base64.StdEncoding.DecodeString(lines[1][:56])
		if err == nil && len(raw) == 42 && string(raw[:2]) == "Ed" {
			keys[[8]byte(raw[2:10])] = ed25519.PublicKey(raw[10:])
		}
	}
	return keys, nil
}

// CheckUpdater does what the installed app will do with the update.
func CheckUpdater(file, signature string, keys map[[8]byte]ed25519.PublicKey) error {
	text, err := base64.StdEncoding.DecodeString(strings.TrimSpace(signature))
	lines := strings.Split(string(text), "\n")
	if err != nil || len(lines) < 4 {
		return errors.New("the updater signature cannot be read")
	}
	raw, err1 := base64.StdEncoding.DecodeString(lines[1])
	whole, err2 := base64.StdEncoding.DecodeString(lines[3])
	comment, found := strings.CutPrefix(lines[2], "trusted comment: ")
	if err1 != nil || err2 != nil || !found || len(raw) != 74 || string(raw[:2]) != "ED" {
		return errors.New("the updater signature cannot be read")
	}
	key, known := keys[[8]byte(raw[2:10])]
	if !known {
		return errors.New("the installed app would refuse this update: it was built with a different updater key")
	}
	sum, err := UpdaterDigest(file)
	if err != nil {
		return err
	}
	if !ed25519.Verify(key, sum, raw[10:]) || !ed25519.Verify(key, append(bytes.Clone(raw[10:]), comment...), whole) {
		return errors.New("the installed app would refuse this update: its signature does not match the file")
	}
	return nil
}

// UpdaterDigest is what an updater signature signs.
func UpdaterDigest(path string) ([]byte, error) {
	file, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer file.Close()
	hash, err := blake2b.New512(nil)
	if err != nil {
		return nil, err
	}
	if _, err := io.Copy(hash, file); err != nil {
		return nil, err
	}
	return hash.Sum(nil), nil
}
