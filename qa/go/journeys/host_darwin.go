package journeys

func osVersion() string { return said("/usr/bin/sw_vers", "-productVersion") }

// launchd names the session a process belongs to. One started over SSH is in Background, not in the desktop's Aqua.
func loginSession() string {
	switch said("/bin/launchctl", "managername") {
	case "Aqua":
		return "desktop"
	case "Background":
		return "background"
	case "System", "LoginWindow":
		return "service"
	}
	return "unknown"
}
