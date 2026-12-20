//go:build unix && !linux && !darwin

package daemon

import (
	"errors"
	"fmt"
	"net"
	"os"
	"syscall"
)

// verifyServerIsCurrentUser on a Unix system other than Linux and macOS (no stdlib peer-credential call): the socket
// file must be a socket owned by the current user (the host binds it 0600). Weaker than the Rust
// getpeereid check: it proves who made the path, not who accepted the connection.
func verifyServerIsCurrentUser(_ *net.UnixConn, endpoint string) error {
	fi, err := os.Lstat(endpoint)
	if err != nil {
		return err
	}
	if fi.Mode()&os.ModeSocket == 0 {
		return fmt.Errorf("%s is not a socket", endpoint)
	}
	st, ok := fi.Sys().(*syscall.Stat_t)
	if !ok {
		return errors.New("cannot read the owner of the endpoint")
	}
	if st.Uid != currentUID() {
		return fmt.Errorf("the endpoint %s is owned by uid %d, not the current user", endpoint, st.Uid)
	}
	return nil
}
