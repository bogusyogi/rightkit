package pack

import (
	"bytes"
	"crypto/ed25519"
	"crypto/subtle"
	"encoding/base64"
	"encoding/binary"
	"errors"
	"fmt"
	"github.com/bogusyogi/rightkit/r2-upload/internal/signed"
	"path/filepath"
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
	sum, err := signed.UpdaterDigest(file)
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

// What the installed app does with an update is checked the same way before an upload.
var (
	updaterKeysIn = signed.UpdaterKeys
	checkUpdater  = signed.CheckUpdater
)
