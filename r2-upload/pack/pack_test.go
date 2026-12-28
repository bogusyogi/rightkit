package pack

import (
	"crypto/ed25519"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/base64"
	"encoding/binary"
	"encoding/hex"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/r2-upload/sign"
	"golang.org/x/crypto/blake2b"
	"golang.org/x/crypto/scrypt"
)

// Made once with `tauri signer`: a public key as an app carries it, and that key's signature of the text "an update\n".
const (
	tauriKey       = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDA5NDgzNTZEODhCRUExRTYKUldUbW9iNkliVFZJQ1FaQmordHdQSzRyTTZpaFRzMHV4NzdMUkFnT1VSUjJKdkxzcXRRaWtRV2gK"
	tauriSignature = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVUbW9iNkliVFZJQ2JqajJQR2tjM2JFQU9CdDVTQjhsV3FNb3VUWXNsUjl3QUUrZmdzelo0dWJCTFEwaDV1UUNLQ081V0FwR0V2RFZmWTA4aFNTTUFlcTBLSWVSRHE3TWdrPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4Mzg0NDU4CWZpbGU6dXBkYXRlLmJpbgprd0NEdm8zc2hyKzYvMTczcWN3Wlk4SHNoMU9uN2ZBYTdNbXRwclhnMUdaK3RhVm1NYU1YVWdmY0NGMHNqWDVnRVRXTWZLOGJoWE41ZWdreXpoOVpCZz09Cg=="
)

func write(t *testing.T, path, text string) string {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(text), 0o755); err != nil {
		t.Fatal(err)
	}
	return path
}

func TestConfigRefusesWhatItDoesNotUnderstand(t *testing.T) {
	good := `{"app":"sample","provider":"r2-rightapps","mac":{"installer":"Sample.dmg","updater":"Sample.app.tar.gz","entitlements":{".":"app.plist"}}}`
	dir := t.TempDir()
	write(t, filepath.Join(dir, "app.plist"), "")
	read := func(text string) error {
		_, err := ReadConfig(write(t, filepath.Join(dir, "right-package.json"), text))
		return err
	}
	if err := read(good); err != nil {
		t.Fatal(err)
	}
	for name, change := range map[string][2]string{
		"a misspelt setting":                {`"entitlements"`, `"entitlement"`},
		"entitlements as one path":          {`{".":"app.plist"}`, `"app.plist"`},
		"an entitlements file not there":    {"app.plist", "gone.plist"},
		"a folder in a download's name":     {`"Sample.dmg"`, `"../Sample.dmg"`},
		"another provider":                  {"r2-rightapps", "elsewhere"},
		"GitHub without a repository":       {"r2-rightapps", "github-releases"},
		"a repository without GitHub":       {`"r2-rightapps"`, `"r2-rightapps","repository":"Orthic-Labs/sample"`},
		"a background that is not there":    {`"installer"`, `"background":"gone.tiff","installer"`},
		"an updater that is not an archive": {"Sample.app.tar.gz", "Sample.zip"},
		"text after the settings":           {`}}}`, `}}}{}`},
	} {
		if read(strings.Replace(good, change[0], change[1], 1)) == nil {
			t.Errorf("%s was accepted", name)
		}
	}
}

// The sums are of what the retired Node tool's dmg-layout.mjs wrote for the same disk image, which the Finder shows correctly today.
func TestDiskImageLooksAsBefore(t *testing.T) {
	link := alias("/m", "HeardRight", ".background/background.tiff",
		node{2, 1766800000, 500e6}, node{20, 1766800001, 0}, node{21, 1766800002, 250e6})
	for name, one := range map[string]struct {
		got  []byte
		want string
	}{
		"link to the background":   {link, "63e058ecca04c6b429781b7f30af581f035a2fb1baa4908bf7d12e2fc66f33b4"},
		"layout with a background": {dsStore("HeardRight.app", link), "245fb20e582b0bf28264fc1aa9589f59248889b491b159aafdcc918cb525100a"},
		"layout without one":       {dsStore("HeardRight.app", nil), "adaf8871c82a84937e824eb7ce37ca8956ed1482c2ff9c588d204e07dbba6bcc"},
	} {
		if sum := sha256.Sum256(one.got); hex.EncodeToString(sum[:]) != one.want {
			t.Errorf("the %s differs", name)
		}
	}
}

// testKey writes a private key the way `tauri signer generate` does, and the public key an app would carry.
func testKey(t *testing.T, seed byte, password string) (private, public string) {
	t.Helper()
	key := ed25519.NewKeyFromSeed([]byte(strings.Repeat(string(rune(seed)), 32)))
	secret := append([]byte{seed, 0, 0, 0, 0, 0, 0, 0}, key...)
	sum := blake2b.Sum256(append([]byte("Ed"), secret...))
	secret = append(secret, sum[:]...)
	raw := append([]byte("EdScB2"), make([]byte, 32)...)
	raw = binary.LittleEndian.AppendUint64(raw, 1048576)
	raw = binary.LittleEndian.AppendUint64(raw, 33554432)
	mask, err := scrypt.Key([]byte(password), raw[6:38], 32768, 8, 1, len(secret))
	if err != nil {
		t.Fatal(err)
	}
	subtle.XORBytes(secret, secret, mask)
	encode := base64.StdEncoding.EncodeToString
	private = encode([]byte("untrusted comment: a test key\n" + encode(append(raw, secret...)) + "\n"))
	id := append([]byte("Ed"), seed, 0, 0, 0, 0, 0, 0, 0)
	public = encode([]byte("untrusted comment: minisign public key\n" + encode(append(id, key.Public().(ed25519.PublicKey)...)) + "\n"))
	return private, public
}

func TestInstalledAppsAcceptTheUpdater(t *testing.T) {
	dir := t.TempDir()
	file := write(t, filepath.Join(dir, "update.bin"), "an update\n")
	// Programs keep texts side by side, so the key has neighbours on both sides.
	app := write(t, filepath.Join(dir, "app"), "https"+tauriKey+"identifier\x00")
	keys, err := updaterKeysIn(app)
	if err != nil || len(keys) != 1 {
		t.Fatalf("found %d keys in the app: %v", len(keys), err)
	}
	if err := checkUpdater(file, tauriSignature, keys); err != nil {
		t.Errorf("Tauri's own signature: %v", err)
	}

	private, public := testKey(t, 1, "")
	key, err := openUpdaterKey(private, "")
	if err != nil {
		t.Fatal(err)
	}
	signature, err := signUpdater(file, key, time.Unix(1, 0))
	if err != nil {
		t.Fatal(err)
	}
	if err := checkUpdater(file, signature, keys); err == nil {
		t.Error("an update signed with another app's key was accepted")
	}
	own, _ := updaterKeysIn(write(t, app, public))
	if err := checkUpdater(file, signature, own); err != nil {
		t.Error(err)
	}
	if err := checkUpdater(write(t, file, "another"), signature, own); err == nil {
		t.Error("a changed update was accepted")
	}
	if _, err := openUpdaterKey(private, "wrong"); err == nil {
		t.Error("a wrong password opened the key")
	}
}

// A terminal that still carried a deleted key's path stopped a Mac whose saved sign-in worked.
func TestSavedNotarySignInComesBeforeTheTerminals(t *testing.T) {
	t.Setenv("APPLE_API_KEY_PATH", "/gone.p8")
	t.Setenv("APPLE_API_KEY", "id")
	t.Setenv("APPLE_API_ISSUER", "issuer")
	accounts := sign.NotaryAccounts()
	if len(accounts) != 2 || accounts[0][0] != "--keychain-profile" || accounts[1][0] != "--key" {
		t.Errorf("signs in with %v", accounts)
	}
	t.Setenv("APPLE_API_ISSUER", "")
	if accounts := sign.NotaryAccounts(); len(accounts) != 1 {
		t.Errorf("half of a CI sign-in was used: %v", accounts)
	}
}
