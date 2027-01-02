package syncserver_test

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"os"
	"os/exec"
	"os/signal"
	"syscall"
	"testing"
	"time"
	"unsafe"

	"github.com/bogusyogi/rightkit/qa/go/programs"
)

var privateConsole = flag.Bool("sync-private-console", false, "run one shutdown case in its own hidden console")

// Windows broadcasts Ctrl+C to an entire console. Never use the Gate console.
func ranInPrivateConsole(t *testing.T) bool {
	t.Helper()
	if *privateConsole {
		if err := checkConsole(0); err != nil {
			t.Fatal(err)
		}
		interrupt := make(chan os.Signal, 1)
		signal.Notify(interrupt, os.Interrupt)
		t.Cleanup(func() { signal.Stop(interrupt) })
		// A detached build can inherit "ignore Ctrl+C". Reset that flag
		// in this private process before its child inherits the setting.
		if ok, _, err := kernel.NewProc("SetConsoleCtrlHandler").Call(0, 0); ok == 0 {
			t.Fatalf("enable Ctrl+C in private console: %v", err)
		}
		return false
	}
	programs.Path(t, "rightkit-vault-sync-server")
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 2*time.Minute)
	defer cancel()
	cmd := exec.CommandContext(ctx, exe, "-test.run=^"+t.Name()+"$", "-sync-private-console", flag.Arg(0))
	const createNewConsole = 0x10
	cmd.SysProcAttr = &syscall.SysProcAttr{CreationFlags: createNewConsole, HideWindow: true}
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("private shutdown test: %v\n%s", err, out)
	}
	return true
}

var kernel = syscall.NewLazyDLL("kernel32.dll")

func platformClose(err error) bool {
	return errors.Is(err, syscall.WSAECONNABORTED) || errors.Is(err, syscall.WSAECONNRESET)
}

// Require this test alone before starting, then exactly this test and its child.
func checkConsole(child int) error {
	var ids [3]uint32
	n, _, err := kernel.NewProc("GetConsoleProcessList").Call(uintptr(unsafe.Pointer(&ids[0])), uintptr(len(ids)))
	if n == 0 {
		return fmt.Errorf("cannot identify private console: %w", err)
	}
	self := uint32(os.Getpid())
	if child == 0 && n == 1 && ids[0] == self {
		return nil
	}
	if child > 0 && n == 2 && ((ids[0] == self && ids[1] == uint32(child)) || (ids[1] == self && ids[0] == uint32(child))) {
		return nil
	}
	return fmt.Errorf("refusing to signal a console with unexpected membership (%d processes)", n)
}

func requestShutdown(p *os.Process) error {
	if err := checkConsole(p.Pid); err != nil {
		return err
	}
	ok, _, err := kernel.NewProc("GenerateConsoleCtrlEvent").Call(syscall.CTRL_C_EVENT, 0)
	if ok == 0 {
		return fmt.Errorf("send Ctrl+C to private console: %w", err)
	}
	return nil
}
