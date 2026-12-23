//go:build !linux

package agentkit

func listPIDs() []int { return nil }

func procInfo(pid int) (ProcSample, bool) { return ProcSample{}, false }
