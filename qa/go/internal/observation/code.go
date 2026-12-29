package observation

import (
	"bytes"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"errors"
	"os"
)

// CodeDigest is the SHA-256 of a Mac program without its signature, so a program Gate stored and the same program signed
// afterwards agree and any other program does not. Signing replaces the signature at the end of the file and three numbers
// that give its size; those alone are left out. It takes a 64-bit program for one processor that has a signature, as Apple's
// linker always writes for Apple silicon, and nothing after it. It proves what the program is, not who signed it.
func CodeDigest(path string) (string, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return "", err
	}
	bad := errors.New("not a signed 64-bit Mac program for one processor")
	const header, segment, signature = 32, 0x19, 0x1d
	le := binary.LittleEndian
	if len(data) < header || le.Uint32(data) != 0xfeedfacf {
		return "", bad
	}
	count, end := le.Uint32(data[16:]), header+uint64(le.Uint32(data[20:]))
	if end > uint64(len(data)) {
		return "", bad
	}
	at, code, linkedit := uint64(header), uint64(0), 0
	for range count {
		if at+8 > end {
			return "", bad
		}
		size := uint64(le.Uint32(data[at+4:]))
		if size < 8 || at+size > end {
			return "", bad
		}
		command := data[at : at+size]
		switch le.Uint32(command) {
		case segment:
			if size < 72 {
				return "", bad
			}
			if string(bytes.TrimRight(command[8:24], "\x00")) == "__LINKEDIT" {
				clear(command[32:40]) // vmsize
				clear(command[48:56]) // filesize
				linkedit++
			}
		case signature:
			if size != 16 || code != 0 {
				return "", bad
			}
			code = uint64(le.Uint32(command[8:]))
			if code < end || code+uint64(le.Uint32(command[12:])) != uint64(len(data)) {
				return "", bad
			}
			clear(command[12:16]) // datasize
		}
		at += size
	}
	if code == 0 || linkedit != 1 || at != end {
		return "", bad
	}
	sum := sha256.Sum256(data[:code])
	return hex.EncodeToString(sum[:]), nil
}
