//go:build darwin && !cgo

package owner

import (
	"errors"
	"os"
)

// checkPrivateACL fails closed: macOS ACLs are read through libc, which needs cgo, and without
// the check an ACL allow entry could expose a token file the mode bits call private.
func checkPrivateACL(*os.File) error {
	return errors.New("the macOS ACL check needs cgo: build with CGO_ENABLED=1 and Xcode command line tools")
}
