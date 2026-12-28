package direct

import (
	"bytes"
	"debug/macho"
	"encoding/binary"
	"errors"
	"fmt"
	"os"
)

// signedByTeam reads from a Mac program's own bytes whose signature it says it has, because codesign is not on Windows. It proves no
// signature: Sign has codesign do that on the Mac.
func signedByTeam(path, team string) error {
	file, err := os.Open(path)
	if err != nil {
		return err
	}
	defer file.Close()
	program, err := macho.NewFile(file)
	if err != nil {
		return fmt.Errorf("is not a Mac program for one processor: %w", err)
	}
	for _, load := range program.Loads {
		raw := load.Raw()
		if len(raw) < 16 || program.ByteOrder.Uint32(raw) != 0x1d { // LC_CODE_SIGNATURE
			continue
		}
		at, size := program.ByteOrder.Uint32(raw[8:]), program.ByteOrder.Uint32(raw[12:])
		if size > 64<<20 {
			break
		}
		blob := make([]byte, size)
		if _, err := file.ReadAt(blob, int64(at)); err != nil {
			return fmt.Errorf("its signature cannot be read: %w", err)
		}
		return checkSignature(blob, team)
	}
	return errors.New("is not signed")
}

// checkSignature looks in the signature for a certificate's part, and in its description of the code for the team and the runtime.
func checkSignature(blob []byte, team string) error {
	// Every number is checked against the length, so a cut or made-up signature is an error and not a crash.
	number := func(from []byte, at uint32) uint32 {
		if uint64(at)+4 > uint64(len(from)) {
			return 0
		}
		return binary.BigEndian.Uint32(from[at:])
	}
	part := func(slot uint32) []byte {
		for n := uint32(0); n < min(number(blob, 8), 64); n++ {
			if at := number(blob, 16+8*n); number(blob, 12+8*n) == slot && uint64(at)+8 <= uint64(len(blob)) {
				return blob[at:min(uint64(at)+uint64(number(blob, at+4)), uint64(len(blob)))]
			}
		}
		return nil
	}
	if number(blob, 0) != 0xfade0cc0 {
		return errors.New("its signature has an unknown form")
	}
	code := part(0)
	if len(part(0x10000)) <= 8 {
		return errors.New("is signed without a certificate")
	}
	if number(code, 12)&0x10000 == 0 {
		return errors.New("is signed without the hardened runtime, which Apple requires")
	}
	name := ""
	if at := number(code, 48); number(code, 8) >= 0x20200 && at > 0 && uint64(at) < uint64(len(code)) {
		text, _, _ := bytes.Cut(code[at:], []byte{0})
		name = string(text)
	}
	if name != team {
		return fmt.Errorf("is signed by team %q, not %s", name, team)
	}
	return nil
}
