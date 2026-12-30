package signed

import (
	"bytes"
	"crypto"
	"debug/macho"
	"encoding/binary"
	"errors"
	"fmt"
	"os"
	"runtime"
	"strings"
	"time"

	codesign "github.com/bogusyogi/rightkit/r2-upload/sign"
)

func isMachO(head []byte) bool {
	for _, magic := range []string{"\xfe\xed\xfa\xce", "\xfe\xed\xfa\xcf", "\xce\xfa\xed\xfe", "\xcf\xfa\xed\xfe", "\xca\xfe\xba\xbe", "\xca\xfe\xba\xbf"} {
		if bytes.HasPrefix(head, []byte(magic)) {
			return true
		}
	}
	return false
}

// verifyMacProgram checks the signature of every processor's part of a Mac program against that part's bytes.
func verifyMacProgram(path string) error {
	content, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	if fat, err := macho.NewFatFile(bytes.NewReader(content)); err == nil {
		for _, arch := range fat.Arches {
			end := uint64(arch.Offset) + uint64(arch.Size)
			if end > uint64(len(content)) {
				return errors.New("is cut short")
			}
			if err := verifyMacPart(content[arch.Offset:end]); err != nil {
				return err
			}
		}
	} else if err := verifyMacPart(content); err != nil {
		return err
	}
	if askSystem && runtime.GOOS == "darwin" {
		_, err = codesign.Run(10*time.Minute, "/usr/bin/codesign", "--verify", "--strict", "--all-architectures", path)
	}
	return err
}

// blobAt gives the blob that starts at an offset of a signature: its magic and length, then its content.
func blobAt(signature []byte, at uint32) []byte {
	if uint64(at)+8 > uint64(len(signature)) {
		return nil
	}
	length := binary.BigEndian.Uint32(signature[at+4:])
	if length < 8 || uint64(at)+uint64(length) > uint64(len(signature)) {
		return nil
	}
	return signature[at : at+length]
}

func verifyMacPart(content []byte) error {
	program, err := macho.NewFile(bytes.NewReader(content))
	if err != nil {
		return fmt.Errorf("is not a Mac program: %w", err)
	}
	unsigned := errors.New("is not signed")
	var offset, size uint64
	for _, load := range program.Loads {
		if raw := load.Raw(); len(raw) >= 16 && program.ByteOrder.Uint32(raw) == 0x1d { // LC_CODE_SIGNATURE
			offset, size = uint64(program.ByteOrder.Uint32(raw[8:])), uint64(program.ByteOrder.Uint32(raw[12:]))
		}
	}
	if size < 12 || offset+size != uint64(len(content)) {
		return unsigned
	}
	signature := content[offset:]
	if binary.BigEndian.Uint32(signature) != 0xfade0cc0 {
		return unsigned
	}
	var directory, cms []byte
	var others [][]byte
	for n := range binary.BigEndian.Uint32(signature[8:]) {
		at := 12 + 8*uint64(n)
		if at+8 > size {
			return unsigned
		}
		slot, blob := binary.BigEndian.Uint32(signature[at:]), blobAt(signature, binary.BigEndian.Uint32(signature[at+4:]))
		switch {
		case blob == nil:
			return unsigned
		case slot == 0 && directory == nil:
			directory = blob
		case slot == 0x10000 && cms == nil:
			cms = blob[8:]
		case slot >= 0x1000 && slot < 0x1006:
			others = append(others, blob)
		case slot == 0 || slot == 0x10000:
			return unsigned
		}
	}
	if len(directory) < 52 || len(cms) == 0 {
		return errors.New("is not signed with a certificate")
	}
	team, flags, err := codeDirectory(directory, content[:offset])
	if err != nil {
		return err
	}
	// The system may go by another directory than the first, so each must be true of the program too.
	for _, other := range others {
		otherTeam, otherFlags, err := codeDirectory(other, content[:offset])
		if err != nil {
			return err
		}
		if otherTeam != team || otherFlags != flags {
			return errors.New("its code directories disagree")
		}
	}
	leaf, _, err := verifyCMS(cms, directory)
	if err != nil {
		return err
	}
	if !strings.HasPrefix(leaf.Subject.CommonName, "Developer ID Application: ") || !strings.HasSuffix(leaf.Subject.CommonName, "("+appleTeam+")") || team != appleTeam {
		return fmt.Errorf("it is signed by %q for team %q, not by our Developer ID", leaf.Subject.CommonName, team)
	}
	if program.Type == macho.TypeExec && flags&0x10000 == 0 {
		return errors.New("is signed without the hardened runtime")
	}
	return nil
}

// codeDirectory checks that a code directory's page hashes are those of code, all of it.
func codeDirectory(d, code []byte) (team string, flags uint32, err error) {
	bad := errors.New("was changed after it was signed, or its signature cannot be read")
	be := binary.BigEndian
	if len(d) < 52 || be.Uint32(d) != 0xfade0c02 {
		return "", 0, bad
	}
	version, flags := be.Uint32(d[8:]), be.Uint32(d[12:])
	slots, count, limit := uint64(be.Uint32(d[16:])), uint64(be.Uint32(d[28:])), uint64(be.Uint32(d[32:]))
	size, kind, page := int(d[36]), d[37], d[39]
	hash := map[byte]crypto.Hash{1: crypto.SHA1, 2: crypto.SHA256, 3: crypto.SHA256, 4: crypto.SHA384}[kind]
	if version < 0x20200 || hash == 0 || size == 0 || size > hash.Size() || page < 12 || page > 16 || limit != uint64(len(code)) ||
		count != (limit+1<<page-1)>>page || slots+count*uint64(size) > uint64(len(d)) {
		return "", 0, bad
	}
	for n := range count {
		from := n << page
		if !bytes.Equal(sum(hash, code[from:min(limit, from+1<<page)])[:size], d[slots+n*uint64(size):][:size]) {
			return "", 0, bad
		}
	}
	if at := be.Uint32(d[48:]); at != 0 && uint64(at) < uint64(len(d)) {
		name, _, _ := strings.Cut(string(d[at:]), "\x00")
		team = name
	}
	return team, flags, nil
}
