// Package signinput validates Windows signing inputs (PE executables and unsigned MSIX packages) before signing.
package signinput

import (
	"archive/zip"
	"bytes"
	"encoding/binary"
	"encoding/xml"
	"errors"
	"fmt"
	"hash/crc32"
	"image/png"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"unicode/utf8"

	"github.com/bogusyogi/rightkit/r2-upload/internal/archive"
)

const (
	foundationNS = "http://schemas.microsoft.com/appx/manifest/foundation/windows10"
	uap10NS      = "http://schemas.microsoft.com/appx/manifest/uap/windows10/10"
	maxXMLBytes  = 4 << 20
	maxFileBytes = 16 << 20
	maxAllBytes  = 64 << 20
	maxEntries   = 256
	maxPNGDim    = 4096
)

var (
	pngMagic = []byte("\x89PNG\r\n\x1a\n")
	priMagic = []byte("mrm_pri2")
	zipMagic = []byte("PK\x03\x04")
	pngAsset = regexp.MustCompile(`^[a-z0-9][a-z0-9._-]*\.png$`)
	// 4+ byte executable and archive signatures refused anywhere inside sparse MSIX binary payloads.
	embeddedMagics = [][]byte{
		[]byte("PK\x03\x04"), []byte("PK\x05\x06"), []byte("MZ\x90\x00"), []byte("PE\x00\x00"),
		[]byte("\x7fELF"), []byte("\xfe\xed\xfa\xce"), []byte("\xfe\xed\xfa\xcf"),
		[]byte("\xce\xfa\xed\xfe"), []byte("\xcf\xfa\xed\xfe"), []byte("\xca\xfe\xba\xbe"), []byte("\xca\xfe\xba\xbf"),
		[]byte("7z\xbc\xaf\x27\x1c"), []byte("\xfd7zXZ\x00"), []byte("Rar!\x1a\x07"),
		[]byte("MSCF\x00\x00\x00\x00"), []byte("\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1"),
		[]byte("xar!"), []byte("pbzx"), []byte("#!/"),
	}
	standardBinaryPNGChunks = map[string]bool{
		"IHDR": true, "PLTE": true, "IDAT": true, "IEND": true, "tRNS": true, "gAMA": true, "cHRM": true,
		"sRGB": true, "iCCP": true, "pHYs": true, "sBIT": true, "bKGD": true, "tIME": true, "zTXt": true,
	}
)

type msixEntry struct {
	low  string
	file *zip.File
}

// Check refuses any file that is neither a clean Windows PE executable nor a valid unsigned MSIX package.
func Check(path string, scanFile func(string) (int, error), scanEntry func(io.Reader) error) error {
	lstat, err := os.Lstat(path)
	if err != nil {
		return err
	}
	if !lstat.Mode().IsRegular() {
		return errors.New("cannot be opened as a regular file")
	}
	f, err := os.Open(path)
	if err != nil {
		return err
	}
	info, err := f.Stat()
	if err != nil || !os.SameFile(lstat, info) {
		if err == nil {
			err = errors.New("file changed while opening")
		}
		return errors.Join(err, f.Close())
	}
	var head [4]byte
	n, err := io.ReadFull(f, head[:])
	if err != nil && !errors.Is(err, io.EOF) && !errors.Is(err, io.ErrUnexpectedEOF) {
		return errors.Join(err, f.Close())
	}
	magic := head[:n]
	if strings.EqualFold(filepath.Ext(path), ".msix") {
		if !bytes.HasPrefix(magic, zipMagic) {
			return errors.Join(errors.New("not a valid MSIX package"), f.Close())
		}
		sparse, err := inspectMSIX(f, info.Size(), scanEntry)
		if err = errors.Join(err, f.Close()); err != nil {
			return fmt.Errorf("%s: %w", filepath.Base(path), err)
		}
		if sparse {
			return nil
		}
	} else {
		if err := f.Close(); err != nil {
			return err
		}
		if len(magic) < 2 || string(magic[:2]) != "MZ" {
			return errors.New("not a Windows executable")
		}
	}
	programs, err := scanFile(path)
	if err != nil {
		return fmt.Errorf("%s: %w", filepath.Base(path), err)
	}
	if programs == 0 {
		return errors.New("no program to check before signing")
	}
	return nil
}

func inspectMSIX(r io.ReaderAt, size int64, scanEntry func(io.Reader) error) (bool, error) {
	z, err := zip.NewReader(r, size)
	if err != nil {
		return false, fmt.Errorf("invalid MSIX archive: %w", err)
	}
	if len(z.File) == 0 {
		return false, errors.New("empty MSIX archive")
	}
	if z.Comment != "" {
		if err := scanEntry(strings.NewReader(z.Comment)); err != nil {
			return false, err
		}
	}
	seen := make(map[string]bool, len(z.File))
	var manifestEntry *zip.File
	entries := make([]msixEntry, 0, len(z.File))
	for _, entry := range z.File {
		low, err := validateEntryName(entry)
		if err != nil {
			return false, err
		}
		if seen[low] {
			return false, fmt.Errorf("duplicate MSIX entry %q", entry.Name)
		}
		seen[low] = true
		if low == "appxsignature.p7x" {
			return false, errors.New("MSIX is already signed (contains AppxSignature.p7x)")
		}
		if low == "appxmanifest.xml" {
			manifestEntry = entry
		}
		entries = append(entries, msixEntry{low: low, file: entry})
	}
	if manifestEntry == nil {
		return false, errors.New("missing AppxManifest.xml")
	}
	manifestBytes, err := readZipEntry(manifestEntry, maxXMLBytes)
	if err != nil {
		return false, fmt.Errorf("AppxManifest.xml: %w", err)
	}
	if err := scanEntry(bytes.NewReader(manifestBytes)); err != nil {
		return false, fmt.Errorf("AppxManifest.xml: %w", err)
	}
	allowExternal, err := parseXML(manifestBytes, true)
	if err != nil {
		return false, fmt.Errorf("AppxManifest.xml: %w", err)
	}
	if allowExternal {
		return true, checkSparseEntries(entries, manifestBytes, scanEntry)
	}
	for _, e := range entries {
		if strings.HasSuffix(e.low, ".png") {
			if err := checkPNGHeader(e.file); err != nil {
				return false, fmt.Errorf("%s: %w", e.file.Name, err)
			}
		}
	}
	return false, nil
}

func validateEntryName(entry *zip.File) (string, error) {
	raw := entry.Name
	if raw == "" {
		return "", errors.New("empty MSIX entry name")
	}
	if strings.HasPrefix(raw, "/") || strings.HasPrefix(raw, `\`) || strings.ContainsAny(raw, "\x00:") {
		return "", fmt.Errorf("unsafe MSIX entry name %q", raw)
	}
	if !entry.Mode().IsRegular() {
		return "", fmt.Errorf("non-regular MSIX entry %q", raw)
	}
	norm := strings.ReplaceAll(raw, `\`, "/")
	for _, seg := range strings.Split(norm, "/") {
		if seg == "" || seg == "." || seg == ".." {
			return "", fmt.Errorf("unsafe MSIX entry path %q", raw)
		}
	}
	return strings.ToLower(norm), nil
}

func readZipEntry(entry *zip.File, limit int64) ([]byte, error) {
	if entry.UncompressedSize64 > uint64(limit) {
		return nil, errors.New("entry exceeds size limit")
	}
	rc, err := entry.Open()
	if err != nil {
		return nil, err
	}
	data, err := io.ReadAll(io.LimitReader(rc, limit+1))
	if err = errors.Join(err, rc.Close()); err != nil {
		return nil, err
	}
	if int64(len(data)) > limit {
		return nil, errors.New("entry exceeds size limit")
	}
	return data, nil
}

func checkPNGHeader(entry *zip.File) error {
	rc, err := entry.Open()
	if err != nil {
		return err
	}
	var sig [8]byte
	_, err = io.ReadFull(rc, sig[:])
	if err = errors.Join(err, rc.Close()); err != nil || !bytes.Equal(sig[:], pngMagic) {
		return errors.New("not a valid PNG")
	}
	return nil
}

func checkSparseEntries(entries []msixEntry, manifestBytes []byte, scanEntry func(io.Reader) error) error {
	if len(entries) > maxEntries {
		return fmt.Errorf("too many entries (%d) in sparse MSIX", len(entries))
	}
	var total int64
	for _, e := range entries {
		limit := int64(maxFileBytes)
		switch {
		case e.low == "appxmanifest.xml":
			total += int64(len(manifestBytes))
			if total > maxAllBytes {
				return errors.New("sparse MSIX exceeds size limit")
			}
			continue
		case e.low == "appxblockmap.xml", e.low == "[content_types].xml":
			limit = maxXMLBytes
		case e.low == "resources.pri", isAllowedPNGAsset(e.low):
		default:
			return fmt.Errorf("disallowed entry %q in sparse identity MSIX", e.file.Name)
		}
		data, err := readZipEntry(e.file, limit)
		if err != nil {
			return fmt.Errorf("%s: %w", e.file.Name, err)
		}
		total += int64(len(data))
		if total > maxAllBytes {
			return errors.New("sparse MSIX exceeds size limit")
		}
		if err := scanEntry(bytes.NewReader(data)); err != nil {
			return fmt.Errorf("%s: %w", e.file.Name, err)
		}
		switch {
		case e.low == "appxblockmap.xml", e.low == "[content_types].xml":
			_, err = parseXML(data, false)
		case e.low == "resources.pri":
			err = validatePRI(data)
		default:
			err = validatePNG(data)
		}
		if err != nil {
			return fmt.Errorf("%s: %w", e.file.Name, err)
		}
	}
	return nil
}

func isAllowedPNGAsset(low string) bool {
	name, ok := strings.CutPrefix(low, "assets/")
	return ok && pngAsset.MatchString(name)
}

func parseXML(data []byte, checkAllowExternal bool) (bool, error) {
	if bytes.IndexByte(data, 0) >= 0 || !utf8.Valid(data) {
		return false, errors.New("not valid UTF-8 XML")
	}
	trimmed := bytes.TrimSpace(bytes.TrimPrefix(data, []byte{0xef, 0xbb, 0xbf}))
	if len(trimmed) == 0 || trimmed[0] != '<' {
		return false, errors.New("does not start with XML")
	}
	dec := xml.NewDecoder(bytes.NewReader(trimmed))
	var stack []xml.Name
	roots, allowCount := 0, 0
	allowExternal, inAllow := false, false
	var allowText strings.Builder
	for {
		tok, err := dec.Token()
		if errors.Is(err, io.EOF) {
			break
		}
		if err != nil {
			return false, fmt.Errorf("malformed XML: %w", err)
		}
		switch t := tok.(type) {
		case xml.Directive:
			return false, errors.New("XML directives are not allowed")
		case xml.CharData:
			if len(stack) == 0 && len(bytes.TrimSpace(t)) > 0 {
				return false, errors.New("unexpected text outside XML root")
			}
			if inAllow {
				allowText.Write(t)
			}
		case xml.StartElement:
			if inAllow {
				return false, errors.New("unexpected nested element in AllowExternalContent")
			}
			if len(stack) == 0 {
				roots++
			}
			if checkAllowExternal && t.Name.Space == uap10NS && t.Name.Local == "AllowExternalContent" {
				allowCount++
				if allowCount > 1 {
					return false, errors.New("duplicate AllowExternalContent")
				}
				if len(stack) == 2 && stack[0] == (xml.Name{Space: foundationNS, Local: "Package"}) && stack[1] == (xml.Name{Space: foundationNS, Local: "Properties"}) {
					inAllow = true
					allowText.Reset()
				}
			}
			stack = append(stack, t.Name)
		case xml.EndElement:
			if inAllow && len(stack) == 3 {
				allowExternal = strings.TrimSpace(allowText.String()) == "true"
				inAllow = false
			}
			stack = stack[:len(stack)-1]
		}
	}
	if roots != 1 {
		return false, errors.New("XML must have exactly one root element")
	}
	return allowExternal, nil
}

func validatePRI(data []byte) error {
	if !bytes.HasPrefix(data, priMagic) {
		return errors.New("not a valid PRI file (missing mrm_pri2 header)")
	}
	if hasEmbeddedMagic(data) {
		return errors.New("PRI contains embedded executable or archive magic")
	}
	return nil
}

func validatePNG(data []byte) error {
	if !bytes.HasPrefix(data, pngMagic) {
		return errors.New("not a valid PNG")
	}
	if hasEmbeddedMagic(data) {
		return errors.New("PNG contains embedded executable or archive magic")
	}
	pos, ended := len(pngMagic), false
	for pos < len(data) {
		if ended || len(data)-pos < 12 {
			return errors.New("malformed PNG chunks or trailing data")
		}
		n := binary.BigEndian.Uint32(data[pos : pos+4])
		if uint64(n) > uint64(len(data)-pos-12) {
			return errors.New("truncated PNG chunk")
		}
		typ := string(data[pos+4 : pos+8])
		body := data[pos+8 : pos+8+int(n)]
		if crc32.ChecksumIEEE(data[pos+4:pos+8+int(n)]) != binary.BigEndian.Uint32(data[pos+8+int(n):pos+12+int(n)]) {
			return errors.New("invalid PNG chunk checksum")
		}
		if !standardBinaryPNGChunks[typ] && hasSuspiciousChunkBytes(body) {
			return errors.New("PNG metadata chunk contains executable or script signature")
		}
		pos += 12 + int(n)
		if typ == "IEND" {
			if n != 0 {
				return errors.New("non-empty PNG IEND chunk")
			}
			ended = true
		}
	}
	if !ended {
		return errors.New("PNG missing IEND chunk")
	}
	cfg, err := png.DecodeConfig(bytes.NewReader(data))
	if err != nil {
		return fmt.Errorf("invalid PNG header: %w", err)
	}
	if cfg.Width <= 0 || cfg.Height <= 0 || cfg.Width > maxPNGDim || cfg.Height > maxPNGDim {
		return errors.New("PNG dimensions out of range")
	}
	if _, err := png.Decode(bytes.NewReader(data)); err != nil {
		return fmt.Errorf("invalid PNG image: %w", err)
	}
	return nil
}

func hasEmbeddedMagic(data []byte) bool {
	for _, magic := range embeddedMagics {
		if bytes.Contains(data, magic) {
			return true
		}
	}
	return false
}

func hasSuspiciousChunkBytes(body []byte) bool {
	if archive.Kind(bytes.NewReader(body)) != "" {
		return true
	}
	for _, magic := range [][]byte{[]byte("MZ"), []byte("PK"), []byte("#!"), {0x1f, 0x8b}} {
		if bytes.Contains(body, magic) {
			return true
		}
	}
	return false
}
