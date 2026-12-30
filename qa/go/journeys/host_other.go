//go:build !darwin && !windows

package journeys

import "os"

func osVersion() string { return said("uname", "-r") }

func loginSession() string {
	switch os.Getenv("XDG_SESSION_TYPE") {
	case "x11", "wayland":
		return "desktop"
	case "tty":
		return "background"
	}
	return "unknown"
}
