package agentkit

import (
	"encoding/json"
	"errors"
	"io"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
	"time"
)

type ProcSample struct {
	PID     int     `json:"pid"`
	PPID    int     `json:"ppid"`
	State   string  `json:"state"`
	CPUSecs float64 `json:"cpu_s"`
	Threads int     `json:"threads"`
	RSSMB   float64 `json:"rss_mb"`
	FDs     int     `json:"fds"`
	Argv0   string  `json:"argv0"`
	Role    string  `json:"role"`
}

type Sample struct {
	T     float64      `json:"t"`
	Procs []ProcSample `json:"procs"`
}

type roleSummary struct {
	Count     int     `json:"count"`
	RSSPeakMB float64 `json:"rss_peak_mb"`
	CPUPctMax float64 `json:"cpu_pct_max"`
	FDsPeak   int     `json:"fds_peak"`
}

type procSummary struct {
	PID         int     `json:"pid"`
	Role        string  `json:"role"`
	Argv0       string  `json:"argv0"`
	SecondsSeen float64 `json:"seconds_seen"`
	RSSFirstMB  float64 `json:"rss_first_mb"`
	RSSPeakMB   float64 `json:"rss_peak_mb"`
	RSSLastMB   float64 `json:"rss_last_mb"`
	ThreadsPeak int     `json:"threads_peak"`
	FDsPeak     int     `json:"fds_peak"`
	CPUPct      float64 `json:"cpu_pct"`
}

type ResourceSummary struct {
	WallSecs         float64                `json:"wall_s"`
	Samples          int                    `json:"samples"`
	TotalRSSPeakMB   float64                `json:"total_rss_peak_mb"`
	ProcessCountPeak int                    `json:"process_count_peak"`
	Roles            map[string]roleSummary `json:"roles"`
	Processes        []procSummary          `json:"processes"`
	CommandRC        *int                   `json:"command_rc,omitempty"`
}

func processRole(command []string) string {
	var args []string
	if len(command) > 1 {
		for _, arg := range command[1:] {
			if arg != "" {
				args = append(args, arg)
			}
		}
	}
	head := args
	if len(head) > 3 {
		head = head[:3]
	}
	for _, verb := range []string{"serve", "run", "review", "mcp-server", "web"} {
		for _, arg := range head {
			if arg == verb {
				return verb
			}
		}
	}
	for _, arg := range args {
		if arg == "-p" || arg == "--print" {
			return "print"
		}
	}
	first := ""
	if len(command) > 0 {
		first = filepath.Base(command[0])
	}
	if strings.HasPrefix(first, product.BinaryName) {
		return "tui"
	}
	return "child"
}

func round(value float64, places int) float64 {
	scale := math.Pow(10, float64(places))
	return math.Round(value*scale) / scale
}

func selectRoots(roots map[int]bool) []ProcSample {
	infos := map[int]ProcSample{}
	for _, pid := range listPIDs() {
		if info, ok := procInfo(pid); ok {
			infos[pid] = info
		}
	}
	chosen := map[int]bool{}
	for pid, info := range infos {
		if strings.HasPrefix(info.Argv0, product.BinaryName) {
			chosen[pid] = true
		}
	}
	if len(roots) > 0 {
		frontier := map[int]bool{}
		for pid := range roots {
			if _, ok := infos[pid]; ok {
				frontier[pid] = true
				chosen[pid] = true
			}
		}
		for len(frontier) > 0 {
			next := map[int]bool{}
			for pid, info := range infos {
				if frontier[info.PPID] && !chosen[pid] {
					next[pid] = true
				}
			}
			for pid := range next {
				chosen[pid] = true
			}
			frontier = next
		}
	}
	var pids []int
	for pid := range chosen {
		pids = append(pids, pid)
	}
	sort.Ints(pids)
	out := []ProcSample{}
	for _, pid := range pids {
		out = append(out, infos[pid])
	}
	return out
}

func Summarise(samples []Sample, wall float64) ResourceSummary {
	type point struct {
		ProcSample
		t float64
	}
	byPID := map[int][]point{}
	var order []int
	for _, sample := range samples {
		for _, proc := range sample.Procs {
			if _, seen := byPID[proc.PID]; !seen {
				order = append(order, proc.PID)
			}
			byPID[proc.PID] = append(byPID[proc.PID], point{proc, sample.T})
		}
	}
	processes := []procSummary{}
	for _, pid := range order {
		series := byPID[pid]
		first, last := series[0], series[len(series)-1]
		span := math.Max(last.t-first.t, 1e-9)
		summary := procSummary{PID: pid, Role: first.Role, Argv0: first.Argv0, SecondsSeen: round(span, 1),
			RSSFirstMB: first.RSSMB, RSSLastMB: last.RSSMB, CPUPct: round(100*(last.CPUSecs-first.CPUSecs)/span, 1)}
		for _, item := range series {
			summary.RSSPeakMB = math.Max(summary.RSSPeakMB, item.RSSMB)
			if item.Threads > summary.ThreadsPeak {
				summary.ThreadsPeak = item.Threads
			}
			if item.FDs > summary.FDsPeak {
				summary.FDsPeak = item.FDs
			}
		}
		processes = append(processes, summary)
	}
	roles := map[string]roleSummary{}
	for _, proc := range processes {
		role := roles[proc.Role]
		role.Count++
		role.RSSPeakMB = math.Max(role.RSSPeakMB, proc.RSSPeakMB)
		role.CPUPctMax = math.Max(role.CPUPctMax, proc.CPUPct)
		if proc.FDsPeak > role.FDsPeak {
			role.FDsPeak = proc.FDsPeak
		}
		roles[proc.Role] = role
	}
	totalPeak, countPeak := 0.0, 0
	for _, sample := range samples {
		total := 0.0
		for _, proc := range sample.Procs {
			total += proc.RSSMB
		}
		totalPeak = math.Max(totalPeak, total)
		if len(sample.Procs) > countPeak {
			countPeak = len(sample.Procs)
		}
	}
	sort.SliceStable(processes, func(i, j int) bool { return processes[i].RSSPeakMB > processes[j].RSSPeakMB })
	return ResourceSummary{WallSecs: round(wall, 1), Samples: len(samples), TotalRSSPeakMB: round(totalPeak, 1),
		ProcessCountPeak: countPeak, Roles: roles, Processes: processes}
}

func RunSampled(cmd *exec.Cmd, outDir string, interval time.Duration, timeout time.Duration, summaryOut io.Writer) (code int, timedOut bool, err error) {
	if err := os.MkdirAll(outDir, 0o755); err != nil {
		return -1, false, err
	}
	samplesFile, err := os.Create(filepath.Join(outDir, "samples.jsonl"))
	if err != nil {
		return -1, false, err
	}
	defer samplesFile.Close()
	if err := cmd.Start(); err != nil {
		return -1, false, err
	}
	done := make(chan error, 1)
	go func() { done <- cmd.Wait() }()
	roots := map[int]bool{cmd.Process.Pid: true}
	start := time.Now()
	var samples []Sample
	var waitErr error
	finished := false
	for !finished {
		sample := Sample{T: round(time.Since(start).Seconds(), 2), Procs: selectRoots(roots)}
		samples = append(samples, sample)
		encoded, _ := json.Marshal(sample)
		samplesFile.Write(append(encoded, '\n'))
		select {
		case waitErr = <-done:
			finished = true
		case <-time.After(interval):
			if timeout > 0 && time.Since(start) > timeout {
				cmd.Process.Kill()
				waitErr = <-done
				timedOut, finished = true, true
			}
		}
	}
	summary := Summarise(samples, time.Since(start).Seconds())
	var exit *exec.ExitError
	if waitErr != nil && errors.As(waitErr, &exit) {
		code = exit.ExitCode()
	} else if waitErr != nil {
		code = -1
	}
	summary.CommandRC = &code
	if err := os.WriteFile(filepath.Join(outDir, "summary.json"), jsonIndentOne(summary), 0o644); err != nil {
		return code, timedOut, err
	}
	if summaryOut != nil {
		brief := map[string]any{"wall_s": summary.WallSecs, "samples": summary.Samples, "total_rss_peak_mb": summary.TotalRSSPeakMB,
			"process_count_peak": summary.ProcessCountPeak, "roles": summary.Roles, "command_rc": code}
		summaryOut.Write(append(jsonIndentOne(brief), '\n'))
	}
	return code, timedOut, nil
}
