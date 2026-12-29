package r2upload

// A release folder says of itself that it was signed. Before any key or token is read, the files are asked.

import (
	"crypto/ed25519"
	"errors"
	"fmt"
	"io"
	"path/filepath"
	"slices"
	"strings"

	"github.com/bogusyogi/rightkit/r2-upload/internal/signed"
)

const msixMark = "msix-authenticode-sha256:"

// VerifySignedRelease opens every file of the plan and checks its signatures, the updater's included.
func VerifySignedRelease(plan *Plan) error {
	tools := signed.Tools{Unpack: Unpack, Kind: func(file io.ReaderAt, size int64) string {
		if isDiskImage(file, size) {
			return "dmg"
		}
		return volumeKind(file)
	}}
	if plan == nil || len(plan.Objects) == 0 {
		return errors.New("no files to check for signatures")
	}
	seen := map[string]map[[8]byte]ed25519.PublicKey{} // by SHA-256: the updater keys of the programs in the file
	for _, object := range plan.Objects {
		name := filepath.Base(object.file)
		// Every object here goes to customers as an installer or an update; the manifest and signatures are not among them.
		if name == latestJSON || strings.HasSuffix(name, ".sig") {
			return fmt.Errorf("%s: a metadata name cannot be an installer or an update", name)
		}
		if _, done := seen[object.SHA256]; done {
			continue
		}
		wantKeys := plan.Body != nil && slices.ContainsFunc(plan.Body.Artifacts, func(a registered) bool { return a.SHA256 == object.SHA256 })
		keys, err := tools.File(object.file, wantKeys)
		if err != nil {
			return fmt.Errorf("%s: %w", name, err)
		}
		seen[object.SHA256] = keys
	}
	if plan.Body == nil {
		return nil
	}
	if len(plan.Body.Artifacts) != 1 {
		return errors.New("the release does not have one updater file")
	}
	updater := plan.Body.Artifacts[0]
	at := slices.IndexFunc(plan.Objects, func(o Object) bool { return o.SHA256 == updater.SHA256 })
	if at < 0 {
		return errors.New("the updater file is not among the files")
	}
	file := plan.Objects[at].file
	for host, one := range plan.Body.Manifest.Platforms {
		if strings.HasPrefix(one.Signature, msixMark) {
			// The signature inside the MSIX, checked above, is the whole of it.
			if one.Signature != msixMark+updater.SHA256 || !strings.EqualFold(filepath.Ext(file), ".msix") {
				return fmt.Errorf("%s: only an MSIX goes without an updater signature", host)
			}
			continue
		}
		if err := signed.CheckUpdater(file, one.Signature, seen[updater.SHA256]); err != nil {
			return fmt.Errorf("%s: %w", host, err)
		}
	}
	return nil
}
