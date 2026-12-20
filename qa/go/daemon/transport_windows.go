//go:build windows

package daemon

import (
	"errors"
	"fmt"
	"io"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"
	"unsafe"
)

// The named-pipe client uses the standard library only: syscall.CreateFile opens the pipe (a
// synchronous handle, not overlapped as the Rust client's is), syscall.ReadFile/WriteFile move
// bytes, and CancelIoEx (kernel32 through syscall.NewLazyDLL) is the abort that wakes a blocked
// read. The protocol is lock-step, so one blocked read never needs a concurrent write.

const (
	errorFileNotFound   syscall.Errno = 2
	errorPipeBusy       syscall.Errno = 231
	errorBrokenPipe     syscall.Errno = 109
	errorOperationAbort syscall.Errno = 995
	errorNoData         syscall.Errno = 232

	processQueryLimitedInformation = 0x1000

	// WinBase.h defines these CreateFile flags. Go's syscall omits them.
	securitySQOSPresent    = 0x00100000
	securityIdentification = 1 << 16 // SecurityIdentification in winnt.h
)

var (
	kernel32                        = syscall.NewLazyDLL("kernel32.dll")
	procCancelIoEx                  = kernel32.NewProc("CancelIoEx")
	procGetNamedPipeServerProcessId = kernel32.NewProc("GetNamedPipeServerProcessId")
)

type pipe struct {
	h         syscall.Handle
	mu        sync.RWMutex // held for reading by every I/O call, for writing to close
	cancelled atomic.Bool
	closeOnce sync.Once
}

func (p *pipe) Read(b []byte) (int, error) {
	if len(b) == 0 {
		return 0, nil
	}
	p.mu.RLock()
	defer p.mu.RUnlock()
	if p.cancelled.Load() {
		return 0, errors.New("connection closed")
	}
	var n uint32
	err := syscall.ReadFile(p.h, b, &n, nil)
	if err != nil {
		switch err {
		case errorBrokenPipe, errorNoData:
			return int(n), io.EOF // the peer closed
		case errorOperationAbort:
			return int(n), errors.New("operation cancelled")
		}
		return int(n), err
	}
	if n == 0 {
		return 0, io.EOF
	}
	return int(n), nil
}

func (p *pipe) Write(b []byte) (int, error) {
	p.mu.RLock()
	defer p.mu.RUnlock()
	if p.cancelled.Load() {
		return 0, errors.New("connection closed")
	}
	total := 0
	for total < len(b) {
		var n uint32
		if err := syscall.WriteFile(p.h, b[total:], &n, nil); err != nil {
			return total, err
		}
		total += int(n)
	}
	return total, nil
}

// cancel interrupts every pending operation, then closes the handle. Idempotent. A call that
// starts between the flag and the CancelIoEx is cancelled by the retry loop.
func (p *pipe) cancel() {
	p.closeOnce.Do(func() {
		// cancelled is read under RLock by the I/O calls; set it before the first CancelIoEx so
		// no later call blocks. A call that raced past the check is interrupted by the loop.
		p.cancelled.Store(true)
		for !p.mu.TryLock() {
			_, _, _ = procCancelIoEx.Call(uintptr(p.h), 0)
			time.Sleep(5 * time.Millisecond)
		}
		_ = syscall.CloseHandle(p.h)
		p.mu.Unlock()
	})
}

// Dial opens the named pipe at endpoint and verifies the server process runs as the current
// user before any byte is exchanged. The pipe is opened with SQOS + SECURITY_IDENTIFICATION, so
// the server can identify the caller but never impersonate it. A busy pipe is retried for up to
// 3 s and a not-yet-created one for up to 1 s (transport.rs open_overlapped).
func Dial(endpoint string) (*Conn, error) {
	h, err := openPipe(endpoint)
	if err != nil {
		return nil, err
	}
	p := &pipe{h: h}
	if err := verifyPipeServerIsCurrentUser(h); err != nil {
		p.cancel()
		return nil, err
	}
	return &Conn{Reader: p, Writer: p, Shutdown: p.cancel}, nil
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

func openPipe(endpoint string) (syscall.Handle, error) {
	name, err := syscall.UTF16PtrFromString(endpoint)
	if err != nil {
		return 0, err
	}
	start := time.Now()
	for {
		h, err := syscall.CreateFile(
			name,
			syscall.GENERIC_READ|syscall.GENERIC_WRITE,
			syscall.FILE_SHARE_READ|syscall.FILE_SHARE_WRITE|syscall.FILE_SHARE_DELETE,
			nil,
			syscall.OPEN_EXISTING,
			syscall.FILE_ATTRIBUTE_NORMAL|securitySQOSPresent|securityIdentification,
			0,
		)
		if err == nil {
			return h, nil
		}
		var limit time.Duration
		switch err {
		case errorPipeBusy:
			limit = 3 * time.Second
		case errorFileNotFound:
			limit = time.Second
		default:
			return 0, err
		}
		if time.Since(start) >= limit {
			return 0, err
		}
		time.Sleep(25 * time.Millisecond)
	}
}

func verifyPipeServerIsCurrentUser(h syscall.Handle) error {
	var pid uint32
	r, _, callErr := procGetNamedPipeServerProcessId.Call(uintptr(h), uintptr(unsafe.Pointer(&pid)))
	if r == 0 {
		return fmt.Errorf("cannot read the pipe's server process: %v", callErr)
	}
	if pid == 0 {
		return errors.New("the pipe's server process id is 0")
	}
	mine, err := currentUserSID()
	if err != nil {
		return err
	}
	theirs, err := processUserSID(pid)
	if err != nil {
		return err
	}
	if !strings.EqualFold(mine, theirs) {
		return fmt.Errorf("the pipe's server (pid %d) runs as another user", pid)
	}
	return nil
}

func currentUserSID() (string, error) {
	tok, err := syscall.OpenCurrentProcessToken()
	if err != nil {
		return "", err
	}
	defer tok.Close()
	return tokenUserSID(tok)
}

func processUserSID(pid uint32) (string, error) {
	ph, err := syscall.OpenProcess(processQueryLimitedInformation, false, pid)
	if err != nil {
		return "", err
	}
	defer syscall.CloseHandle(ph)
	var tok syscall.Token
	if err := syscall.OpenProcessToken(ph, syscall.TOKEN_QUERY, &tok); err != nil {
		return "", err
	}
	defer tok.Close()
	return tokenUserSID(tok)
}

func tokenUserSID(tok syscall.Token) (string, error) {
	u, err := tok.GetTokenUser()
	if err != nil {
		return "", err
	}
	return u.User.Sid.String()
}
