package signed

import (
	"archive/zip"
	"bytes"
	"crypto"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/asn1"
	"encoding/binary"
	"math"
	"math/big"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// der writes one element with its parts inside.
func der(tag byte, parts ...[]byte) []byte {
	var body []byte
	for _, part := range parts {
		body = append(body, part...)
	}
	return marshal(asn1.RawValue{FullBytes: header(tag, len(body), body)})
}

func header(tag byte, length int, body []byte) []byte {
	if length < 0x80 {
		return append([]byte{tag, byte(length)}, body...)
	}
	size := big.NewInt(int64(length)).Bytes()
	return append(append([]byte{tag, 0x80 | byte(len(size))}, size...), body...)
}

func marshal(value any) []byte {
	out, err := asn1.Marshal(value)
	if err != nil {
		panic(err)
	}
	return out
}

func oid(numbers ...int) []byte { return marshal(asn1.ObjectIdentifier(numbers)) }

// certificates makes a root and a code signing certificate it issued.
func certificates(t *testing.T, name string) (root, leaf *x509.Certificate, key *ecdsa.PrivateKey) {
	t.Helper()
	make := func(template, parent *x509.Certificate, public, private any) *x509.Certificate {
		raw, err := x509.CreateCertificate(rand.Reader, template, parent, public, private)
		if err != nil {
			t.Fatal(err)
		}
		certificate, err := x509.ParseCertificate(raw)
		if err != nil {
			t.Fatal(err)
		}
		return certificate
	}
	newKey := func() *ecdsa.PrivateKey {
		key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
		if err != nil {
			t.Fatal(err)
		}
		return key
	}
	rootKey, key := newKey(), newKey()
	from, to := time.Now().Add(-time.Hour), time.Now().Add(time.Hour)
	template := &x509.Certificate{SerialNumber: big.NewInt(1), Subject: pkix.Name{CommonName: "Test Root"}, NotBefore: from, NotAfter: to,
		IsCA: true, BasicConstraintsValid: true, KeyUsage: x509.KeyUsageCertSign}
	root = make(template, template, &rootKey.PublicKey, rootKey)
	leaf = make(&x509.Certificate{SerialNumber: big.NewInt(2), Subject: pkix.Name{CommonName: name}, NotBefore: from, NotAfter: to,
		ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageCodeSigning}}, root, &key.PublicKey, rootKey)
	return root, leaf, key
}

// signedProgram is the smallest Windows program debug/pe reads, with an Authenticode signature by leaf.
func signedProgram(t *testing.T, leaf *x509.Certificate, key *ecdsa.PrivateKey) []byte {
	t.Helper()
	const optional, checksum, entry, size = 0x40 + 4 + 20, 0x40 + 4 + 20 + 64, 0x40 + 4 + 20 + 112 + 32, 0x200
	program := make([]byte, size)
	le := binary.LittleEndian
	copy(program, "MZ")
	le.PutUint32(program[0x3c:], 0x40)
	copy(program[0x40:], "PE\x00\x00")
	le.PutUint16(program[0x44:], 0x8664) // machine
	le.PutUint16(program[0x54:], 240)    // size of the optional header
	le.PutUint16(program[optional:], 0x20b)
	le.PutUint32(program[optional+108:], 16) // data directories

	digest := sha256.New()
	digest.Write(program[:checksum])
	digest.Write(program[checksum+4 : entry])
	digest.Write(program[entry+8:])
	cms := authenticodeFor(t, leaf, key, digest.Sum(nil))

	record := make([]byte, (8+len(cms)+7)&^7)
	le.PutUint32(record, uint32(8+len(cms)))
	le.PutUint16(record[4:], 0x200)
	le.PutUint16(record[6:], 2)
	copy(record[8:], cms)
	le.PutUint32(program[entry:], size)
	le.PutUint32(program[entry+4:], uint32(len(record)))
	return append(program, record...)
}

// authenticodeFor is a Windows signature block by leaf that vouches for digest.
func authenticodeFor(t *testing.T, leaf *x509.Certificate, key *ecdsa.PrivateKey, digest []byte) []byte {
	t.Helper()
	sha := der(0x30, oid(2, 16, 840, 1, 101, 3, 4, 2, 1))
	content := append(der(0x30, oid(1, 3, 6, 1, 4, 1, 311, 2, 1, 15)), der(0x30, sha, marshal(digest))...)
	contentDigest := sha256.Sum256(content)
	attributes := der(0x30, oid(1, 2, 840, 113549, 1, 9, 4), der(0x31, marshal(contentDigest[:])))
	asSet := sha256.Sum256(der(0x31, attributes))
	signature, err := key.Sign(rand.Reader, asSet[:], crypto.SHA256)
	if err != nil {
		t.Fatal(err)
	}
	timestamp := der(0x30, oid(1, 3, 6, 1, 4, 1, 311, 3, 3, 1), der(0x31, der(0x30)))
	signer := der(0x30, marshal(1), der(0x30, leaf.RawIssuer, marshal(leaf.SerialNumber)), sha, der(0xa0, attributes),
		der(0x30, oid(1, 2, 840, 10045, 4, 3, 2)), marshal(signature), der(0xa1, timestamp))
	return der(0x30, oid(1, 2, 840, 113549, 1, 7, 2), der(0xa0, der(0x30, marshal(1), der(0x31, sha),
		der(0x30, oid(1, 3, 6, 1, 4, 1, 311, 2, 1, 4), der(0xa0, der(0x30, content))), der(0xa0, leaf.Raw), der(0x31, signer))))
}

func TestOnlyOurSignatureFromATrustedRootOverTheseBytes(t *testing.T) {
	ownRoots, system := signingRoots, askSystem
	t.Cleanup(func() { signingRoots, askSystem = ownRoots, system })
	askSystem = false
	check := func(name string, program []byte, trusted *x509.Certificate, want string) {
		t.Helper()
		signingRoots = ownRoots
		if trusted != nil {
			signingRoots = x509.NewCertPool()
			signingRoots.AddCert(trusted)
		}
		path := filepath.Join(t.TempDir(), "setup.exe")
		if err := os.WriteFile(path, program, 0o600); err != nil {
			t.Fatal(err)
		}
		_, err := Tools{Kind: nil}.File(path, false)
		if want == "" && err != nil || want != "" && (err == nil || !strings.Contains(err.Error(), want)) {
			t.Errorf("%s: want %q, got %v", name, want, err)
		}
	}
	root, leaf, key := certificates(t, windowsPublisher)
	good := signedProgram(t, leaf, key)
	check("signed", good, root, "")
	check("self-signed", good, nil, "does not lead to a trusted root")
	changed := append([]byte(nil), good...)
	changed[0x1ff] ^= 1
	check("changed", changed, root, "changed after it was signed")
	check("added to", append(append([]byte(nil), good...), make([]byte, 8)...), root, "is not signed")
	otherRoot, other, otherKey := certificates(t, "Someone Else")
	check("another publisher", signedProgram(t, other, otherKey), otherRoot, "it is signed by")
}

// A size too large for a signed number must not count back into the signed part of a package.
func TestAnMSIXEntryCannotReachPastTheSignature(t *testing.T) {
	ownRoots, system := signingRoots, askSystem
	t.Cleanup(func() { signingRoots, askSystem = ownRoots, system })
	root, leaf, key := certificates(t, windowsPublisher)
	signingRoots, askSystem = x509.NewCertPool(), false
	signingRoots.AddCert(root)

	var out bytes.Buffer
	z := zip.NewWriter(&out)
	add := func(name string, body []byte, claimed uint64) {
		w, err := z.CreateRaw(&zip.FileHeader{Name: name, Method: zip.Store, CompressedSize64: claimed, UncompressedSize64: uint64(len(body))})
		if err == nil {
			_, err = w.Write(body)
		}
		if err != nil {
			t.Fatal(err)
		}
	}
	add("payload", []byte("x"), math.MaxUint64)
	signature := append([]byte("PKCX"), authenticodeFor(t, leaf, key, []byte("APPX"))...)
	add("AppxSignature.p7x", signature, uint64(len(signature)))
	if err := z.Close(); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(t.TempDir(), "app.msix")
	if err := os.WriteFile(path, out.Bytes(), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := (Tools{}).File(path, false); err == nil || !strings.Contains(err.Error(), "added after signing") {
		t.Errorf("want the entry refused, got %v", err)
	}
}
