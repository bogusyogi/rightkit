//go:build unix

package daemon

import (
	"fmt"
	"net"
	"os"
)

// Dial connects to the Unix socket at endpoint and verifies, before any byte is exchanged, that
// the server runs as the current user (a squatter on the path would otherwise receive the
// hello). transport.rs asks the OS for the peer credentials of the connected socket; Linux does
// the same here (SO_PEERCRED), other Unix systems check the owner of the socket file, because
// the standard library has no peer-credential call there.
func Dial(endpoint string) (*Conn, error) {
	c, err := net.Dial("unix", endpoint)
	if err != nil {
		return nil, err
	}
	uc, ok := c.(*net.UnixConn)
	if !ok {
		_ = c.Close()
		return nil, fmt.Errorf("%s did not open a Unix connection", endpoint)
	}
	if err := verifyServerIsCurrentUser(uc, endpoint); err != nil {
		_ = uc.Close()
		return nil, err
	}
	return &Conn{Reader: uc, Writer: uc, Shutdown: func() { _ = uc.Close() }}, nil
}

// Probe reports whether something answers at endpoint (connect, then drop).
func Probe(endpoint string) bool {
	c, err := Dial(endpoint)
	if err != nil {
		return false
	}
	c.Shutdown()
	return true
}

func currentUID() uint32 { return uint32(os.Geteuid()) }
