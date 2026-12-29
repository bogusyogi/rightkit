package journeys

import (
	"context"
	"os"
	"os/exec"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/proc"
)

// Host says where a run was asked for. The same app can pass at the desk and fail over SSH, where the login keychain is locked or
// there is no desktop, so a receipt that leaves it out proves neither.
type Host struct {
	OS      string `json:"os"`
	Session string `json:"login_session"` // desktop, background, service, remote-desktop or unknown
	Remote  bool   `json:"over_ssh"`
}

func host() Host {
	h := Host{OS: "unknown", Session: loginSession()}
	for _, name := range []string{"SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"} {
		h.Remote = h.Remote || os.Getenv(name) != ""
	}
	if version := osVersion(); version != "" {
		h.OS = version
	}
	return h
}

// said is the first line a system program prints, or nothing.
func said(program string, args ...string) string {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, program, args...)
	cmd.SysProcAttr = proc.PlainSysProcAttr()
	out, err := cmd.Output()
	if err != nil {
		return ""
	}
	line, _, _ := strings.Cut(strings.TrimSpace(string(out)), "\n")
	return strings.TrimSpace(line)
}
