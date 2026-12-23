//go:build windows

package e2e

import (
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"strings"
	"sync"
	"syscall"
	"unicode/utf16"
	"unsafe"
)

const (
	procThreadAttributePseudoConsole = 0x00020016
	extendedStartupInfoPresent       = 0x00080000
	createUnicodeEnvironment         = 0x00000400
)

var (
	kernel32                          = syscall.NewLazyDLL("kernel32.dll")
	procCreatePseudoConsole           = kernel32.NewProc("CreatePseudoConsole")
	procResizePseudoConsole           = kernel32.NewProc("ResizePseudoConsole")
	procClosePseudoConsole            = kernel32.NewProc("ClosePseudoConsole")
	procInitializeProcThreadAttribute = kernel32.NewProc("InitializeProcThreadAttributeList")
	procUpdateProcThreadAttribute     = kernel32.NewProc("UpdateProcThreadAttribute")
	procDeleteProcThreadAttributeList = kernel32.NewProc("DeleteProcThreadAttributeList")
)

var errNoPTYPair = errors.New("Windows terminals are started through ConPTY, not a PTY file pair")

type startupInfoEx struct {
	syscall.StartupInfo
	attributeList unsafe.Pointer
}

type conPTY struct {
	input    *os.File
	output   *os.File
	childIn  syscall.Handle
	childOut syscall.Handle
	mu       sync.Mutex
	console  syscall.Handle
	hungUp   bool
}

func init() {
	spawnNative = spawnConPTY
}

func openPTY() (*os.File, *os.File, error) {
	return nil, nil, errNoPTYPair
}

func setWinsize(file *os.File, rows, cols int) error {
	return errNoPTYPair
}

func coord(rows, cols int) uintptr {
	return uintptr(uint16(cols)) | uintptr(uint16(rows))<<16
}

func (c *conPTY) Read(buffer []byte) (int, error) {
	return c.output.Read(buffer)
}

func (c *conPTY) Write(data []byte) (int, error) {
	sent := data
	if n := len(data); n > 0 && data[n-1] == '\n' && (n == 1 || data[n-2] != '\r') {
		sent = append(append([]byte(nil), data[:n-1]...), '\r')
	}
	return c.input.Write(sent)
}

func (c *conPTY) Resize(rows, cols int) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.hungUp {
		return os.ErrClosed
	}
	if result, _, _ := procResizePseudoConsole.Call(uintptr(c.console), coord(rows, cols)); int32(result) < 0 {
		return fmt.Errorf("ResizePseudoConsole: HRESULT 0x%08x", uint32(result))
	}
	return nil
}

func (c *conPTY) hangup() {
	c.mu.Lock()
	defer c.mu.Unlock()
	if !c.hungUp {
		c.hungUp = true
		procClosePseudoConsole.Call(uintptr(c.console))
	}
}

func (c *conPTY) Close() error {
	c.hangup()
	return errors.Join(c.input.Close(), c.output.Close())
}

func (c *conPTY) releaseChildEnds() {
	syscall.CloseHandle(c.childIn)
	syscall.CloseHandle(c.childOut)
}

func (c *conPTY) abort() {
	c.releaseChildEnds()
	c.output.Close()
	c.hangup()
	c.input.Close()
}

func newConPTY(rows, cols int) (*conPTY, error) {
	for _, proc := range []*syscall.LazyProc{procCreatePseudoConsole, procResizePseudoConsole, procClosePseudoConsole} {
		if err := proc.Find(); err != nil {
			return nil, err
		}
	}
	var inputRead, inputWrite, outputRead, outputWrite syscall.Handle
	if err := syscall.CreatePipe(&inputRead, &inputWrite, nil, 0); err != nil {
		return nil, err
	}
	if err := syscall.CreatePipe(&outputRead, &outputWrite, nil, 0); err != nil {
		syscall.CloseHandle(inputRead)
		syscall.CloseHandle(inputWrite)
		return nil, err
	}
	var console syscall.Handle
	result, _, _ := procCreatePseudoConsole.Call(coord(rows, cols), uintptr(inputRead), uintptr(outputWrite), 0, uintptr(unsafe.Pointer(&console)))
	if int32(result) < 0 {
		for _, handle := range []syscall.Handle{inputRead, inputWrite, outputRead, outputWrite} {
			syscall.CloseHandle(handle)
		}
		return nil, fmt.Errorf("CreatePseudoConsole: HRESULT 0x%08x", uint32(result))
	}
	return &conPTY{
		input:    os.NewFile(uintptr(inputWrite), "conpty-input"),
		output:   os.NewFile(uintptr(outputRead), "conpty-output"),
		childIn:  inputRead,
		childOut: outputWrite,
		console:  console,
	}, nil
}

func environmentBlock(env []string) ([]uint16, error) {
	hasSystemRoot := false
	for _, entry := range env {
		if strings.IndexByte(entry, 0) >= 0 {
			return nil, syscall.EINVAL
		}
		name, _, _ := strings.Cut(entry, "=")
		hasSystemRoot = hasSystemRoot || strings.EqualFold(name, "SYSTEMROOT")
	}
	if !hasSystemRoot {
		env = append(append([]string(nil), env...), "SYSTEMROOT="+os.Getenv("SYSTEMROOT"))
	}
	return utf16.Encode([]rune(strings.Join(env, "\x00") + "\x00\x00")), nil
}

func createAttached(cmd *exec.Cmd, console syscall.Handle, hold func(process, thread syscall.Handle) error) (*os.Process, error) {
	if cmd.Err != nil {
		return nil, cmd.Err
	}
	application, err := syscall.UTF16PtrFromString(cmd.Path)
	if err != nil {
		return nil, err
	}
	quoted := make([]string, len(cmd.Args))
	for index, arg := range cmd.Args {
		quoted[index] = syscall.EscapeArg(arg)
	}
	commandLine, err := syscall.UTF16PtrFromString(strings.Join(quoted, " "))
	if err != nil {
		return nil, err
	}
	var directory *uint16
	if cmd.Dir != "" {
		if directory, err = syscall.UTF16PtrFromString(cmd.Dir); err != nil {
			return nil, err
		}
	}
	environment, err := environmentBlock(cmd.Env)
	if err != nil {
		return nil, err
	}
	var size uintptr
	procInitializeProcThreadAttribute.Call(0, 1, 0, uintptr(unsafe.Pointer(&size)))
	if size == 0 {
		return nil, errors.New("InitializeProcThreadAttributeList reported no size")
	}
	attributes := make([]byte, size)
	startup := &startupInfoEx{attributeList: unsafe.Pointer(&attributes[0])}
	startup.Cb = uint32(unsafe.Sizeof(*startup))
	startup.Flags = syscall.STARTF_USESTDHANDLES
	if ok, _, err := procInitializeProcThreadAttribute.Call(uintptr(startup.attributeList), 1, 0, uintptr(unsafe.Pointer(&size))); ok == 0 {
		return nil, fmt.Errorf("InitializeProcThreadAttributeList: %w", err)
	}
	defer procDeleteProcThreadAttributeList.Call(uintptr(startup.attributeList))
	if ok, _, err := procUpdateProcThreadAttribute.Call(uintptr(startup.attributeList), 0, procThreadAttributePseudoConsole, uintptr(console), unsafe.Sizeof(console), 0, 0); ok == 0 {
		return nil, fmt.Errorf("UpdateProcThreadAttribute: %w", err)
	}
	var info syscall.ProcessInformation
	flags := uint32(extendedStartupInfoPresent | createUnicodeEnvironment)
	if hold != nil {
		flags |= createSuspended
	}
	if err := syscall.CreateProcess(application, commandLine, nil, nil, false, flags, &environment[0], directory, &startup.StartupInfo, &info); err != nil {
		return nil, fmt.Errorf("CreateProcess %s: %w", cmd.Path, err)
	}
	defer syscall.CloseHandle(info.Thread)
	defer syscall.CloseHandle(info.Process)
	if hold != nil {
		if err := hold(info.Process, info.Thread); err != nil {
			syscall.TerminateProcess(info.Process, 1)
			return nil, err
		}
	}
	process, err := os.FindProcess(int(info.ProcessId))
	if err != nil {
		syscall.TerminateProcess(info.Process, 1)
		return nil, err
	}
	return process, nil
}

func spawnConPTY(s *Sandbox, cmd *exec.Cmd, rows, cols int) (io.ReadWriteCloser, func() int, error) {
	console, err := newConPTY(rows, cols)
	if err != nil {
		return nil, nil, err
	}
	s.prepare(cmd, true)
	process, err := createAttached(cmd, console.console, nil)
	if err != nil {
		console.abort()
		return nil, nil, err
	}
	console.releaseChildEnds()
	cmd.Process = process
	wait := func() int {
		state, err := process.Wait()
		console.hangup()
		if err != nil {
			return -1
		}
		return state.ExitCode()
	}
	return console, wait, nil
}
