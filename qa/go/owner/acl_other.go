//go:build unix && !darwin

package owner

import "os"

// checkPrivateACL does nothing off macOS: a Linux default ACL is masked by the 0600 creation
// mode (the mask becomes ---), so named entries grant nothing, as rightkit-fs documents.
func checkPrivateACL(*os.File) error { return nil }
