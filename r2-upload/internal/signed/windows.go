package signed

import (
	"archive/zip"
	"bytes"
	"crypto"
	"crypto/x509/pkix"
	"debug/pe"
	"encoding/asn1"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"os"
)

// authenticode checks a Windows signature block and returns the digest it vouches for.
func authenticode(der []byte) (crypto.Hash, []byte, error) {
	leaf, content, err := verifyCMS(der, nil)
	if err != nil {
		return 0, nil, err
	}
	if leaf.Subject.CommonName != windowsPublisher {
		return 0, nil, fmt.Errorf("it is signed by %q, not %s", leaf.Subject.CommonName, windowsPublisher)
	}
	// SpcIndirectDataContent: what kind of file, then the digest of it.
	var kind asn1.RawValue
	var digest struct {
		Algorithm pkix.AlgorithmIdentifier
		Digest    []byte
	}
	rest, err := asn1.Unmarshal(content, &kind)
	if err == nil {
		_, err = asn1.Unmarshal(rest, &digest)
	}
	hash, known := digestOIDs[digest.Algorithm.Algorithm.String()]
	if err != nil || !known {
		return 0, nil, errors.New("the signature does not say which file it is for")
	}
	return hash, digest.Digest, nil
}

// verifyWindowsProgram checks the Authenticode signature of a program against the program's own bytes.
func verifyWindowsProgram(path string) error {
	content, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	unsigned := errors.New("is not signed")
	program, err := pe.NewFile(bytes.NewReader(content))
	if err != nil || len(content) < 0x40 {
		return fmt.Errorf("is not a Windows program: %v", err)
	}
	optional := int(binary.LittleEndian.Uint32(content[0x3c:])) + 4 + 20
	var table pe.DataDirectory
	directories := 0
	switch header := program.OptionalHeader.(type) {
	case *pe.OptionalHeader64:
		directories, table = 112, header.DataDirectory[pe.IMAGE_DIRECTORY_ENTRY_SECURITY]
	case *pe.OptionalHeader32:
		directories, table = 96, header.DataDirectory[pe.IMAGE_DIRECTORY_ENTRY_SECURITY]
	default:
		return unsigned
	}
	checksum, entry := optional+64, optional+directories+8*pe.IMAGE_DIRECTORY_ENTRY_SECURITY
	start, size := int(table.VirtualAddress), int(table.Size)
	// The signature is the last thing in the file: nothing after it is left unsigned.
	if size < 8 || start < entry+8 || start+size != len(content) {
		return unsigned
	}
	certificate := content[start:]
	length := int(binary.LittleEndian.Uint32(certificate))
	if length < 8 || length > size || size-length >= 8 || binary.LittleEndian.Uint16(certificate[6:]) != 2 {
		return unsigned
	}
	hash, want, err := authenticode(certificate[8:length])
	if err != nil {
		return err
	}
	h := hash.New()
	h.Write(content[:checksum])
	h.Write(content[checksum+4 : entry])
	h.Write(content[entry+8 : start])
	if !bytes.Equal(h.Sum(nil), want) {
		return errors.New("was changed after it was signed")
	}
	return askWindows(path)
}

// verifyMSIX checks an MSIX package: the bytes of its files, and its block map and content types, are the signed ones.
func verifyMSIX(path string) error {
	content, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	z, err := zip.NewReader(bytes.NewReader(content), int64(len(content)))
	if err != nil {
		return fmt.Errorf("is not a package: %w", err)
	}
	entries := map[string]*zip.File{}
	for _, f := range z.File {
		if entries[f.Name] != nil {
			return fmt.Errorf("holds %s twice", f.Name)
		}
		entries[f.Name] = f
	}
	read := func(name string) ([]byte, error) {
		f := entries[name]
		if f == nil || f.UncompressedSize64 > 64<<20 {
			return nil, fmt.Errorf("is not signed: no usable %s", name)
		}
		r, err := f.Open()
		if err != nil {
			return nil, err
		}
		defer r.Close()
		return io.ReadAll(r)
	}
	const signatureName = "AppxSignature.p7x"
	signature, err := read(signatureName)
	if err != nil || !bytes.HasPrefix(signature, []byte("PKCX")) {
		return errors.New("is not signed")
	}
	hash, digests, err := authenticode(signature[4:])
	if err != nil {
		return err
	}
	if hash != crypto.SHA256 || !bytes.HasPrefix(digests, []byte("APPX")) || (len(digests)-4)%36 != 0 {
		return errors.New("its signature is not an MSIX signature")
	}
	signed := map[string][]byte{}
	for at := 4; at < len(digests); at += 36 {
		signed[string(digests[at:at+4])] = digests[at+4 : at+36]
	}
	// Where the signature's own record starts: every other file lies before it, and those bytes are signed.
	data, err := entries[signatureName].DataOffset()
	if err != nil {
		return err
	}
	start := -1
	for at := int(data) - 30 - len(signatureName); at >= 0 && at >= int(data)-30-len(signatureName)-0xffff; at-- {
		if string(content[at:at+4]) == "PK\x03\x04" && int(binary.LittleEndian.Uint16(content[at+26:])) == len(signatureName) &&
			at+30+len(signatureName)+int(binary.LittleEndian.Uint16(content[at+28:])) == int(data) {
			start = at
			break
		}
	}
	if start < 0 {
		return errors.New("its signature cannot be placed")
	}
	for _, f := range z.File {
		offset, err := f.DataOffset()
		if err != nil {
			return err
		}
		// The size is what the package claims: compared so that no value of it can wrap around.
		if f.Name != signatureName && (offset > int64(start) || f.CompressedSize64 > uint64(int64(start)-offset)) {
			return fmt.Errorf("%s was added after signing", f.Name)
		}
	}
	if !bytes.Equal(sum(hash, content[:start]), signed["AXPC"]) {
		return errors.New("was changed after it was signed")
	}
	for mark, name := range map[string]string{"AXBM": "AppxBlockMap.xml", "AXCT": "[Content_Types].xml"} {
		file, err := read(name)
		if err != nil {
			return err
		}
		if !bytes.Equal(sum(hash, file), signed[mark]) {
			return fmt.Errorf("%s was changed after it was signed", name)
		}
	}
	return askWindows(path)
}
