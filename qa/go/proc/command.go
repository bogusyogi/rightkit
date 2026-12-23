//go:build windows || linux || darwin

// Package proc runs the child processes of a journey: plain and contained
// commands, process-tree kill, capped output capture and the process table.
package proc

import (
	"errors"
	"os"
	"os/exec"
	"runtime"
	"strings"
)

// Stdio says where a standard stream of a command goes.
type Stdio int

const (
	StdioInherit Stdio = iota
	StdioNull
	StdioPiped
)

type envOp struct {
	key    string
	value  string
	remove bool
}

// Command describes a program to start. Its methods set it up and return it.
type Command struct {
	Program string
	Argv    []string
	Dir     string
	envOps  []envOp
	inMode  Stdio
	outMode Stdio
	errMode Stdio
}

// NewCommand describes program with no arguments and inherited streams.
func NewCommand(program string) *Command {
	return &Command{Program: program}
}

// Arg appends one argument.
func (c *Command) Arg(a string) *Command { c.Argv = append(c.Argv, a); return c }

// Args appends arguments.
func (c *Command) Args(a ...string) *Command { c.Argv = append(c.Argv, a...); return c }

// CurrentDir sets the working directory.
func (c *Command) CurrentDir(dir string) *Command { c.Dir = dir; return c }

// Env sets an environment variable of the child.
func (c *Command) Env(key, value string) *Command {
	c.envOps = append(c.envOps, envOp{key: key, value: value})
	return c
}

// EnvRemove removes a variable from the child environment.
func (c *Command) EnvRemove(key string) *Command {
	c.envOps = append(c.envOps, envOp{key: key, remove: true})
	return c
}

// Stdin says where standard input comes from.
func (c *Command) Stdin(m Stdio) *Command { c.inMode = m; return c }

// Stdout says where standard output goes.
func (c *Command) Stdout(m Stdio) *Command { c.outMode = m; return c }

// Stderr says where standard error goes.
func (c *Command) Stderr(m Stdio) *Command { c.errMode = m; return c }

func sameEnvKey(a, b string) bool {
	if runtime.GOOS == "windows" {
		return strings.EqualFold(a, b)
	}
	return a == b
}

// Environ returns the environment the child will get.
func (c *Command) Environ() []string {
	env := os.Environ()
	for _, op := range c.envOps {
		kept := make([]string, 0, len(env)+1)
		for _, entry := range env {
			key, _, _ := strings.Cut(entry, "=")
			if key != "" && sameEnvKey(key, op.key) {
				continue
			}
			kept = append(kept, entry)
		}
		if !op.remove {
			kept = append(kept, op.key+"="+op.value)
		}
		env = kept
	}
	return env
}

// ExecCmd returns an exec.Cmd with the program, arguments, directory and environment.
func (c *Command) ExecCmd() *exec.Cmd {
	cmd := exec.Command(c.Program, c.Argv...)
	cmd.Dir = c.Dir
	cmd.Env = c.Environ()
	return cmd
}

// Spawn starts the command without containment. Piped streams are refused.
func (c *Command) Spawn() (*exec.Cmd, error) {
	cmd := c.ExecCmd()
	cmd.SysProcAttr = PlainSysProcAttr()
	for _, m := range []Stdio{c.inMode, c.outMode, c.errMode} {
		if m == StdioPiped {
			return nil, errors.New("a piped stream needs an owned command; Spawn supports inherit and null only")
		}
	}
	if c.inMode == StdioInherit {
		cmd.Stdin = os.Stdin
	}
	if c.outMode == StdioInherit {
		cmd.Stdout = os.Stdout
	}
	if c.errMode == StdioInherit {
		cmd.Stderr = os.Stderr
	}
	if err := cmd.Start(); err != nil {
		return nil, err
	}
	return cmd, nil
}

// OwnedCommand is a command whose process tree the caller owns.
type OwnedCommand struct {
	command    *Command
	killOnExit bool
}

// Owned makes a command contained: its tree can be listed and killed.
func Owned(command *Command) *OwnedCommand {
	return &OwnedCommand{command: command}
}

// KillOnParentExit ties the child to the life of this process.
func (o *OwnedCommand) KillOnParentExit(enabled bool) *OwnedCommand {
	o.killOnExit = enabled
	return o
}

// ExitStatus is how a process ended.
type ExitStatus struct {
	exitCode OptI32
}

// Code is the exit code, or None when the process did not exit by itself.
func (s ExitStatus) Code() OptI32 { return s.exitCode }

// Success reports an exit code of 0.
func (s ExitStatus) Success() bool { return s.exitCode == Some(0) }

// ExitStatusOf reads the status of a waited process.
func ExitStatusOf(state *os.ProcessState) ExitStatus {
	if state == nil || !state.Exited() {
		return ExitStatus{}
	}
	return ExitStatus{exitCode: Some(int32(state.ExitCode()))}
}
