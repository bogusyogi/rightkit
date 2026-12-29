package archive

import (
	"bytes"
	"io"
)

// Kind names the archive kinds that only 7-Zip opens here, as it names them, whatever the file is called.
func Kind(file io.ReaderAt) string {
	head := make([]byte, 262)
	n, _ := file.ReadAt(head, 0)
	head = head[:n]
	for magic, kind := range map[string]string{"7z\xbc\xaf\x27\x1c": "7z", "\xfd7zXZ\x00": "xz", "xar!": "xar", "\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1": "Compound",
		"MSCF\x00\x00\x00\x00": "Cab", "BZh": "bzip2", "\x28\xb5\x2f\xfd": "zstd", "070701": "Cpio", "070702": "Cpio", "070707": "Cpio"} {
		if bytes.HasPrefix(head, []byte(magic)) {
			return kind
		}
	}
	if n == len(head) && n == 262 && string(head[257:]) == "ustar" {
		return "tar"
	}
	return ""
}
