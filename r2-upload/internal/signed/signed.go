// Package signed checks that release files carry our signatures: each program over its own bytes, from a certificate
// that leads to Microsoft's or Apple's root. Revocation is not looked up; the systems that install the files do that.
package signed

import (
	"bytes"
	"crypto"
	"crypto/ecdsa"
	"crypto/ed25519"
	"crypto/rsa"
	_ "crypto/sha1"
	_ "crypto/sha256"
	_ "crypto/sha512"
	"crypto/x509"
	"crypto/x509/pkix"
	"embed"
	"encoding/asn1"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"maps"
	"math/big"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/r2-upload/internal/archive"
	codesign "github.com/bogusyogi/rightkit/r2-upload/sign"
)

const (
	windowsPublisher = "Damned Ventures LLC"
	appleTeam        = "6KLGD3LLKF"
	maxNesting       = 4 // how deep an archive inside an archive is followed
)

//go:embed roots/*.cer
var rootFiles embed.FS

// signingRoots and askSystem are variables so that tests can sign with a root of their own, which no system trusts.
var (
	signingRoots = embeddedRoots()
	askSystem    = true
)

func embeddedRoots() *x509.CertPool {
	pool := x509.NewCertPool()
	names, err := fs.Glob(rootFiles, "roots/*.cer")
	if err != nil || len(names) == 0 {
		panic("no signing roots are embedded")
	}
	for _, name := range names {
		der, err := rootFiles.ReadFile(name)
		if err != nil {
			panic(err)
		}
		certificate, err := x509.ParseCertificate(der)
		if err != nil {
			panic(err)
		}
		pool.AddCert(certificate)
	}
	return pool
}

// Tools opens installers and disk images.
type Tools struct {
	Kind   func(file io.ReaderAt, size int64) string // "dmg" or a volume's file system; empty for anything else
	Unpack func(path, kind, dir string) error
}

// File checks every program in a release file, and gives the updater keys of those programs when wantKeys asks.
func (t Tools) File(path string, wantKeys bool) (map[[8]byte]ed25519.PublicKey, error) {
	head, err := headOf(path)
	if err != nil {
		return nil, err
	}
	keys := map[[8]byte]ed25519.PublicKey{}
	switch {
	case strings.EqualFold(filepath.Ext(path), ".msix"):
		return keys, verifyMSIX(path)
	case bytes.HasPrefix(head, []byte("MZ")):
		if err := verifyWindowsProgram(path); err != nil {
			return nil, err
		}
		if !wantKeys {
			return keys, nil
		}
		// The updater's key is in the program the installer carries, which must be ours as well.
		return keys, inUnpacked(func(dir string) error { return t.Unpack(path, "nsis", dir) }, func(dir string) error {
			return filepath.WalkDir(dir, func(at string, entry fs.DirEntry, err error) error {
				if err != nil || !entry.Type().IsRegular() {
					return err
				}
				if head, err := headOf(at); err != nil || !bytes.HasPrefix(head, []byte("MZ")) {
					return err
				}
				found, err := UpdaterKeys(at)
				if err != nil || len(found) == 0 {
					return err
				}
				maps.Copy(keys, found)
				return verifyWindowsProgram(at)
			})
		})
	}
	programs, err := t.verifyInside(path, 0, keys)
	if err == nil && programs == 0 {
		err = errors.New("found no signed program inside")
	}
	return keys, err
}

func headOf(path string) ([]byte, error) {
	file, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer file.Close()
	head := make([]byte, 4)
	n, err := io.ReadFull(file, head)
	if errors.Is(err, io.EOF) || errors.Is(err, io.ErrUnexpectedEOF) {
		err = nil
	}
	return head[:n], err
}

func inUnpacked(fill, use func(dir string) error) (err error) {
	dir, err := os.MkdirTemp("", "right-upload-")
	if err != nil {
		return err
	}
	defer func() { err = errors.Join(err, os.RemoveAll(dir)) }()
	if err := fill(dir); err != nil {
		return fmt.Errorf("cannot be opened to check its signatures: %w", err)
	}
	return use(dir)
}

// verifyInside checks every Mac or Windows program in a disk image or archive, and says how many there were.
func (t Tools) verifyInside(path string, depth int, keys map[[8]byte]ed25519.PublicKey) (programs int, err error) {
	if depth > maxNesting {
		return 0, errors.New("archives are nested too deeply to check their signatures")
	}
	file, err := os.Open(path)
	if err != nil {
		return 0, err
	}
	defer file.Close()
	info, err := file.Stat()
	if err != nil {
		return 0, err
	}
	head, err := headOf(path)
	if err != nil {
		return 0, err
	}
	var fill func(string) error
	kind := t.Kind(file, info.Size())
	switch {
	case kind != "":
		fill = func(dir string) error { return t.Unpack(path, kind, dir) }
	case bytes.HasPrefix(head, []byte("PK\x03\x04")):
		fill = func(dir string) error { return archive.Zip(file, info.Size(), dir) }
	case bytes.HasPrefix(head, []byte{0x1f, 0x8b}):
		fill = func(dir string) error { return archive.Gzip(file, dir) }
	case isMachO(head), bytes.HasPrefix(head, []byte("MZ")):
		if depth == 0 {
			return 0, errors.New("is a program on its own, not a release file")
		}
		if isMachO(head) {
			err = verifyMacProgram(path)
		} else {
			err = verifyWindowsProgram(path)
		}
		if err != nil {
			return 0, err
		}
		found, err := UpdaterKeys(path)
		maps.Copy(keys, found)
		return 1, err
	default:
		return 0, nil
	}
	err = inUnpacked(fill, func(dir string) error {
		return filepath.WalkDir(dir, func(at string, entry fs.DirEntry, err error) error {
			if err != nil || !entry.Type().IsRegular() {
				return err
			}
			n, err := t.verifyInside(at, depth+1, keys)
			programs += n
			if err != nil {
				name, _ := filepath.Rel(dir, at)
				return fmt.Errorf("%s: %w", name, err)
			}
			return nil
		})
	})
	return programs, err
}

// CMS (PKCS#7) signed data, as far as code signing uses it.
type contentInfo struct {
	Type    asn1.ObjectIdentifier
	Content asn1.RawValue `asn1:"explicit,optional,tag:0"`
}

type signedData struct {
	Version          int
	DigestAlgorithms asn1.RawValue
	Content          contentInfo
	Certificates     asn1.RawValue `asn1:"optional,tag:0"`
	CRLs             asn1.RawValue `asn1:"optional,tag:1"`
	SignerInfos      []signerInfo  `asn1:"set"`
}

type signerInfo struct {
	Version int
	Signer  struct {
		Issuer asn1.RawValue
		Serial *big.Int
	}
	DigestAlgorithm    pkix.AlgorithmIdentifier
	SignedAttributes   asn1.RawValue `asn1:"optional,tag:0"`
	SignatureAlgorithm pkix.AlgorithmIdentifier
	Signature          []byte
	UnsignedAttributes asn1.RawValue `asn1:"optional,tag:1"`
}

var (
	oidSignedData    = asn1.ObjectIdentifier{1, 2, 840, 113549, 1, 7, 2}
	oidMessageDigest = asn1.ObjectIdentifier{1, 2, 840, 113549, 1, 9, 4}
	oidPSS           = asn1.ObjectIdentifier{1, 2, 840, 113549, 1, 1, 10}
	// The three ways a signature says when it was made.
	oidTimestamps = []asn1.ObjectIdentifier{
		{1, 3, 6, 1, 4, 1, 311, 3, 3, 1}, {1, 2, 840, 113549, 1, 9, 6}, {1, 2, 840, 113549, 1, 9, 16, 2, 14},
	}
	digestOIDs = map[string]crypto.Hash{"2.16.840.1.101.3.4.2.1": crypto.SHA256, "2.16.840.1.101.3.4.2.2": crypto.SHA384, "2.16.840.1.101.3.4.2.3": crypto.SHA512}
)

// attributes reads a set of signed or unsigned attributes: each name with its values.
func attributes(set []byte) (map[string]asn1.RawValue, error) {
	out := map[string]asn1.RawValue{}
	for len(set) > 0 {
		var one struct {
			Type   asn1.ObjectIdentifier
			Values asn1.RawValue
		}
		rest, err := asn1.Unmarshal(set, &one)
		if err != nil {
			return nil, err
		}
		if _, twice := out[one.Type.String()]; twice {
			return nil, errors.New("the signature repeats an attribute")
		}
		out[one.Type.String()], set = one.Values, rest
	}
	return out, nil
}

// verifyCMS checks a signature and its certificate chain. detached is the signed content; when nil the signature
// carries the content itself, which is returned.
func verifyCMS(der, detached []byte) (*x509.Certificate, []byte, error) {
	bad := func(why string, err error) (*x509.Certificate, []byte, error) {
		if err != nil {
			why += ": " + err.Error()
		}
		return nil, nil, errors.New(why)
	}
	der, err := definiteLengths(der)
	if err != nil {
		return bad("the signature cannot be read", err)
	}
	var outer contentInfo
	if _, err := asn1.Unmarshal(der, &outer); err != nil || !outer.Type.Equal(oidSignedData) {
		return bad("the signature cannot be read", err)
	}
	var data signedData
	if _, err := asn1.Unmarshal(outer.Content.Bytes, &data); err != nil || len(data.SignerInfos) != 1 {
		return bad("the signature does not have one signer", err)
	}
	signer := data.SignerInfos[0]
	certificates, err := x509.ParseCertificates(data.Certificates.Bytes)
	if err != nil {
		return bad("the signature's certificates cannot be read", err)
	}
	var leaf *x509.Certificate
	intermediates := x509.NewCertPool()
	for _, certificate := range certificates {
		intermediates.AddCert(certificate)
		if bytes.Equal(certificate.RawIssuer, signer.Signer.Issuer.FullBytes) && certificate.SerialNumber.Cmp(signer.Signer.Serial) == 0 {
			leaf = certificate
		}
	}
	if leaf == nil {
		return bad("the signature does not hold the signer's certificate", nil)
	}
	content := detached
	if content == nil {
		var inner asn1.RawValue
		if _, err := asn1.Unmarshal(data.Content.Content.Bytes, &inner); err != nil {
			return bad("the signed content cannot be read", err)
		}
		content = inner.Bytes
	}
	hash, known := digestOIDs[signer.DigestAlgorithm.Algorithm.String()]
	if !known {
		return bad("the signature does not use SHA-2", nil)
	}
	signed, err := attributes(signer.SignedAttributes.Bytes)
	if err != nil {
		return bad("the signed attributes cannot be read", err)
	}
	var digest []byte
	if _, err := asn1.Unmarshal(signed[oidMessageDigest.String()].Bytes, &digest); err != nil || !bytes.Equal(digest, sum(hash, content)) {
		return bad("the signature is not over this content", nil)
	}
	var algorithm x509.SignatureAlgorithm
	switch leaf.PublicKey.(type) {
	case *rsa.PublicKey:
		algorithm = map[crypto.Hash]x509.SignatureAlgorithm{crypto.SHA256: x509.SHA256WithRSA, crypto.SHA384: x509.SHA384WithRSA, crypto.SHA512: x509.SHA512WithRSA}[hash]
		if signer.SignatureAlgorithm.Algorithm.Equal(oidPSS) {
			algorithm = map[crypto.Hash]x509.SignatureAlgorithm{crypto.SHA256: x509.SHA256WithRSAPSS, crypto.SHA384: x509.SHA384WithRSAPSS, crypto.SHA512: x509.SHA512WithRSAPSS}[hash]
		}
	case *ecdsa.PublicKey:
		algorithm = map[crypto.Hash]x509.SignatureAlgorithm{crypto.SHA256: x509.ECDSAWithSHA256, crypto.SHA384: x509.ECDSAWithSHA384, crypto.SHA512: x509.ECDSAWithSHA512}[hash]
	}
	// What is signed is the attributes as a SET, not under the tag they are stored with.
	asSet := append([]byte{0x31}, signer.SignedAttributes.FullBytes[1:]...)
	if err := leaf.CheckSignature(algorithm, asSet, signer.Signature); err != nil {
		return bad("the signature does not verify", err)
	}
	unsigned, err := attributes(signer.UnsignedAttributes.Bytes)
	if err != nil {
		return bad("the unsigned attributes cannot be read", err)
	}
	if !slices.ContainsFunc(oidTimestamps, func(o asn1.ObjectIdentifier) bool { _, has := unsigned[o.String()]; return has }) {
		return bad("the signature has no timestamp", nil)
	}
	// Apple marks its certificates with its own critical extensions.
	leafCopy := *leaf
	leafCopy.UnhandledCriticalExtensions = slices.DeleteFunc(slices.Clone(leaf.UnhandledCriticalExtensions), func(o asn1.ObjectIdentifier) bool {
		return strings.HasPrefix(o.String(), "1.2.840.113635.")
	})
	// A timestamped signature outlives its certificate, and Azure's last days: the chain is judged as of its issue.
	if _, err := leafCopy.Verify(x509.VerifyOptions{Roots: signingRoots, Intermediates: intermediates, CurrentTime: leaf.NotBefore.Add(time.Minute),
		KeyUsages: []x509.ExtKeyUsage{x509.ExtKeyUsageCodeSigning}}); err != nil {
		return bad("the signer's certificate does not lead to a trusted root", err)
	}
	return leaf, content, nil
}

func sum(hash crypto.Hash, content []byte) []byte {
	h := hash.New()
	h.Write(content)
	return h.Sum(nil)
}

// definiteLengths rewrites BER with open-ended lengths, which Apple's signer writes, as encoding/asn1 reads it.
func definiteLengths(in []byte) ([]byte, error) {
	out, _, err := element(in, 0)
	return out, err
}

func element(in []byte, depth int) (out, rest []byte, err error) {
	short := errors.New("the signature is cut short")
	if depth > 40 || len(in) < 2 || in[0]&0x1f == 0x1f {
		return nil, nil, short
	}
	tag, length, at := in[0], int(in[1]), 2
	open := length == 0x80
	if length > 0x80 {
		n := length & 0x7f
		if n > 4 || len(in) < 2+n {
			return nil, nil, short
		}
		length = 0
		for _, b := range in[2 : 2+n] {
			length = length<<8 | int(b)
		}
		at += n
	}
	constructed := tag&0x20 != 0
	if open && !constructed || !open && (length < 0 || length > len(in)-at) {
		return nil, nil, short
	}
	var body []byte
	switch {
	case !constructed:
		body, rest = in[at:at+length], in[at+length:]
	default:
		inside := in[at:]
		if !open {
			inside, rest = in[at:at+length], in[at+length:]
		}
		for {
			if open && len(inside) >= 2 && inside[0] == 0 && inside[1] == 0 {
				rest = inside[2:]
				break
			}
			if !open && len(inside) == 0 {
				break
			}
			child, after, err := element(inside, depth+1)
			if err != nil {
				return nil, nil, err
			}
			body, inside = append(body, child...), after
		}
	}
	out = []byte{tag}
	if len(body) < 0x80 {
		out = append(out, byte(len(body)))
	} else {
		size := big.NewInt(int64(len(body))).Bytes()
		out = append(append(out, 0x80|byte(len(size))), size...)
	}
	return append(out, body...), rest, nil
}

// askWindows has Windows' own tool judge the file too, where it is installed.
func askWindows(path string) error {
	if !askSystem || runtime.GOOS != "windows" || !codesign.HasSigntool() {
		return nil
	}
	return codesign.CheckWindowsFile(path)
}
