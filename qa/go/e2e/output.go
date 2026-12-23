package e2e

import (
	"bytes"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"runtime"
	"strings"
)

// BufferedOutput runs cmd to completion and returns its final state and both
// streams. An unsuccessful exit is reported by the state, not by err. It has no
// deadline and contains no process tree.
func BufferedOutput(cmd *exec.Cmd) (state *os.ProcessState, stdout, stderr []byte, err error) {
	var out, errOut bytes.Buffer
	cmd.Stdout = &out
	cmd.Stderr = &errOut
	if runErr := cmd.Run(); runErr != nil {
		var exited *exec.ExitError
		if !errors.As(runErr, &exited) {
			return nil, nil, nil, runErr
		}
	}
	return cmd.ProcessState, out.Bytes(), errOut.Bytes(), nil
}

// JoinPathList joins paths into one search-path value as Rust's
// std::env::join_paths does, refusing a segment the platform cannot carry.
func JoinPathList(paths []string) (string, error) {
	separator := string(os.PathListSeparator)
	parts := make([]string, len(paths))
	for i, path := range paths {
		if runtime.GOOS == "windows" {
			if strings.Contains(path, "\"") {
				return "", errors.New("path segment contains `\"`")
			}
			if strings.Contains(path, separator) {
				path = "\"" + path + "\""
			}
		} else if strings.Contains(path, separator) {
			return "", fmt.Errorf("path segment contains separator `%s`", separator)
		}
		parts[i] = path
	}
	return strings.Join(parts, separator), nil
}
