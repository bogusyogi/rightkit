package e2e

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
)

// SHA256Hex is the lower-case hex SHA-256 of data.
func SHA256Hex(data []byte) string {
	sum := sha256.Sum256(data)
	return hex.EncodeToString(sum[:])
}

// FileDigests maps each of names that is a file under root to the SHA-256 of
// its content. A name that is not a file is left out.
func FileDigests(root string, names []string) (map[string]string, error) {
	digests := map[string]string{}
	for _, name := range names {
		path := filepath.Join(root, name)
		if !IsFile(path) {
			continue
		}
		digest, err := SHA256File(path)
		if err != nil {
			return nil, fmt.Errorf("digest %s: %w", path, err)
		}
		digests[name] = digest
	}
	return digests, nil
}

// FilesHolding reads every file under root and returns one "<path> holds
// <needle>" line for each needle found in a file.
func FilesHolding(root string, needles []string) ([]string, error) {
	var hits []string
	err := filepath.WalkDir(root, func(path string, entry fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if IsDir(path) {
			if entry.Type()&fs.ModeSymlink == 0 {
				return nil
			}
			linked, err := FilesHolding(path+string(os.PathSeparator), needles)
			hits = append(hits, linked...)
			return err
		}
		data, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		for _, needle := range needles {
			if bytes.Contains(data, []byte(needle)) {
				hits = append(hits, fmt.Sprintf("%s holds %s", path, needle))
			}
		}
		return nil
	})
	if err != nil {
		return hits, fmt.Errorf("search %s: %w", root, err)
	}
	return hits, nil
}
