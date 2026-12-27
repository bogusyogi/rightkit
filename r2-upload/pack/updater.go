package pack

import (
	"bytes"
	"crypto/ed25519"
	"crypto/subtle"
	"encoding/base64"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"time"

	"golang.org/x/crypto/blake2b"
	"golang.org/x/crypto/scrypt"
)

// The updater inside every app accepts an update only with a minisign signature from the key it was built with.

type updaterKey struct {
	id      [8]byte
	private ed25519.PrivateKey
}

// publicKeyText is how Tauri writes a public key into an app: base64 of a file that starts "untrusted comment".
var publicKeyText = regexp.MustCompile(`dW50cnVzdGVkIGNvbW1lbnQ6[A-Za-z0-9+/]+={0,2}`)

// updaterKeysIn finds the public keys an app's main program was built with.
func updaterKeysIn(program string) (map[[8]byte]ed25519.PublicKey, error) {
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

// openUpdaterKey reads the private key as `tauri signer generate` wrote it.
func openUpdaterKey(text, password string) (*updaterKey, error) {
	bad := errors.New("the updater key is not a Tauri signing key")
	file, err := base64.StdEncoding.DecodeString(strings.TrimSpace(text))
	if err != nil {
		return nil, bad
	}
	lines := strings.Split(string(file), "\n")
	if len(lines) < 2 {
		return nil, bad
	}
	raw, err := base64.StdEncoding.DecodeString(strings.TrimSpace(lines[1]))
	if err != nil || len(raw) != 158 || string(raw[:2]) != "Ed" || string(raw[4:6]) != "B2" {
		return nil, bad
	}
	secret := raw[54:]
	switch string(raw[2:4]) {
	case "Sc":
		n, r, p := scryptCost(binary.LittleEndian.Uint64(raw[38:]), binary.LittleEndian.Uint64(raw[46:]))
		mask, err := scrypt.Key([]byte(password), raw[6:38], n, r, p, len(secret))
		if err != nil {
			return nil, bad
		}
		subtle.XORBytes(secret, secret, mask)
	case "\x00\x00":
	default:
		return nil, bad
	}
	sum := blake2b.Sum256(append([]byte("Ed"), secret[:72]...))
	if !bytes.Equal(sum[:], secret[72:]) {
		return nil, errors.New("the updater key does not open with its password")
	}
	return &updaterKey{id: [8]byte(secret[:8]), private: ed25519.PrivateKey(secret[8:72])}, nil
}

// scryptCost is libsodium's rule for turning a key's stored limits into scrypt's settings.
func scryptCost(ops, memory uint64) (n, r, p int) {
	r = 8
	ops = max(ops, 32768)
	most := memory / uint64(r*128)
	if ops < memory/32 {
		most = ops / uint64(r*4)
	}
	power := 1
	for power < 30 && uint64(1)<<power <= most/2 {
		power++
	}
	p = 1
	if ops >= memory/32 {
		p = max(1, int(min(ops/4>>power, 0x3fffffff))/r)
	}
	return 1 << power, r, p
}

// signUpdater writes the signature that goes with file, in the form the updater reads.
func signUpdater(file string, key *updaterKey, now time.Time) (string, error) {
	sum, err := blake2bOf(file)
	if err != nil {
		return "", err
	}
	signature := ed25519.Sign(key.private, sum)
	comment := fmt.Sprintf("timestamp:%d\tfile:%s", now.Unix(), filepath.Base(file))
	whole := ed25519.Sign(key.private, append(bytes.Clone(signature), comment...))
	encode := base64.StdEncoding.EncodeToString
	text := "untrusted comment: signature from tauri secret key\n" + encode(append(append([]byte("ED"), key.id[:]...), signature...)) +
		"\ntrusted comment: " + comment + "\n" + encode(whole) + "\n"
	return encode([]byte(text)), nil
}

// checkUpdater does what the installed app will do with the update.
func checkUpdater(file, signature string, keys map[[8]byte]ed25519.PublicKey) error {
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
	sum, err := blake2bOf(file)
	if err != nil {
		return err
	}
	if !ed25519.Verify(key, sum, raw[10:]) || !ed25519.Verify(key, append(bytes.Clone(raw[10:]), comment...), whole) {
		return errors.New("the installed app would refuse this update: its signature does not match the file")
	}
	return nil
}

func blake2bOf(path string) ([]byte, error) {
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
