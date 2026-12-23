//go:build windows || linux || darwin

package proc

// ProcessEntry is one row of the process table. PGID is zero on Windows.
type ProcessEntry struct {
	PID             uint32
	ParentPID       uint32
	CommandLine     string
	WorkingSetBytes OptU64
	PGID            uint32
	// Created is the creation time in FILETIME ticks on Windows. It is zero
	// elsewhere, and for a process that cannot be opened.
	Created int64
}

// ProcessUsage is the memory a process holds.
type ProcessUsage struct {
	ResidentBytes  uint64
	FootprintBytes uint64
}

// ProcessTable lists the processes of the computer.
func ProcessTable() ([]ProcessEntry, error) { return platformProcessTable() }

// ProcessUsageOf reads the memory use of one process.
func ProcessUsageOf(pid uint32) (ProcessUsage, error) { return platformProcessUsageOf(pid) }

// DescendantsOf lists the descendants of root in table.
func DescendantsOf(table []ProcessEntry, root uint32) []uint32 {
	children := map[uint32][]uint32{}
	for _, e := range table {
		if e.PID != e.ParentPID {
			children[e.ParentPID] = append(children[e.ParentPID], e.PID)
		}
	}
	var out []uint32
	seen := map[uint32]bool{root: true}
	queue := []uint32{root}
	for len(queue) > 0 {
		next := queue[0]
		queue = queue[1:]
		for _, kid := range children[next] {
			if !seen[kid] {
				seen[kid] = true
				out = append(out, kid)
				queue = append(queue, kid)
			}
		}
	}
	return out
}
