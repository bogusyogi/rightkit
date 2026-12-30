//go:build darwin

package rightctl

import (
	"bufio"
	_ "embed"
	"errors"
	"fmt"
	"os/exec"
	"strconv"
	"strings"
	"time"
)

//go:embed behind_darwin.js
var behindScript string

// watchScreen has one osascript look ten times a second. It answers in lines: "ready", then "PID WHAT" for each new sighting.
var watchScreen screenWatch = func(folder string, ready func(), see func(sighting), stop <-chan struct{}) error {
	cmd := exec.Command("/usr/bin/osascript", "-l", "JavaScript", "-e", behindScript, folder)
	lines, err := cmd.StdoutPipe()
	if err != nil {
		return err
	}
	var said strings.Builder
	cmd.Stderr = &said
	if err := cmd.Start(); err != nil {
		return err
	}
	finished := make(chan struct{})
	defer close(finished)
	late := time.AfterFunc(30*time.Second, func() { _ = cmd.Process.Kill() })
	defer late.Stop()
	go func() {
		select {
		case <-stop:
			_ = cmd.Process.Kill()
		case <-finished:
		}
	}()
	for scan := bufio.NewScanner(lines); scan.Scan(); {
		if scan.Text() == "ready" {
			late.Stop()
			ready()
			continue
		}
		number, what, _ := strings.Cut(scan.Text(), " ")
		if pid, err := strconv.Atoi(number); err == nil && pid > 0 {
			see(sighting{pid, what})
		}
	}
	if err := cmd.Wait(); err != nil {
		return fmt.Errorf("%w: %s", err, strings.TrimSpace(said.String()))
	}
	return errors.New("osascript ended")
}
