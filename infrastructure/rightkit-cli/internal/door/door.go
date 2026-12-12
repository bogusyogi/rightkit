// Package door is how an application reaches the gate: three commands, each
// one gate invocation.
//
//	rightkit check     Class A only                         gate run --to check
//	rightkit compile   Class A, then the local compile      gate run --to compile
//	rightkit ci        those two, then the repository's CI  gate run --to ci
//
// The door decides nothing. It names the commit, starts the gate, waits for
// the jobs the gate queued, and says what the gate said. It runs no check and
// no compiler, keeps no cache and no state, and has no way round the gate: if
// the gate's service is down, it says so and stops.
//
// With --one-shot it starts `gate ci` instead (the same pipeline in one
// process, in a GATE_HOME of the run's own), for hosted CI and private cloud
// builders. The owner's machines never use it: a home of its own is a budget
// and a cache of its own.
package door

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"time"
)

// Exit codes, as the gate's own.
const (
	ExitOK      = 0
	ExitFailed  = 1
	ExitUsage   = 2
	ExitDown    = 3
	ExitTimeout = 4
)

// MaxTimeoutS enforces G16: no single unapproved command may exceed 60 minutes wall clock.
const MaxTimeoutS = 60 * 60

type Options struct {
	Root       string
	Commit     string // a revision; HEAD when empty
	To         string // check, compile, ci, package
	OneShot    bool
	Workspaces []string
	TimeoutS   int
	Gate       string // the gate program; "gate" on the PATH when empty
	Err        io.Writer
}

// CI is what the third command did about CI. Qualified is always false: the gate starts CI, it does not wait
// for it, and a run that was started has not passed. The result is the workflow run's own conclusion.
type CI struct {
	State     string `json:"state"` // dispatched, already-dispatched, not-dispatched
	Qualified bool   `json:"qualified"`
	Workflow  string `json:"workflow,omitempty"`
	RequestID string `json:"request_id,omitempty"`
	Reason    string `json:"reason,omitempty"`
}

// Output is where the gate stored what a step declared as its outputs, with the authoritative SHA-256 digests
// the gate returned for each file (rustright fbd696b0 E2).
type Output struct {
	Workspace string            `json:"workspace"`
	Step      string            `json:"step"`
	Class     string            `json:"class,omitempty"`
	Key       string            `json:"key"`
	Dir       string            `json:"dir"`
	Sha256    map[string]string `json:"sha256,omitempty"`
}

type Result struct {
	Command   string           `json:"command"`
	Commit    string           `json:"commit"`
	Local     string           `json:"local"` // pass, fail, refused, timeout, gate-down
	Reason    string           `json:"reason,omitempty"`
	ClassA    map[string]any   `json:"class_a,omitempty"`
	Cached    []string         `json:"cached,omitempty"`
	Jobs      []map[string]any `json:"jobs,omitempty"`
	Outputs   []Output         `json:"outputs,omitempty"`
	Anomalies []string         `json:"unexpected_rebuilds,omitempty"`
	CI        *CI              `json:"ci,omitempty"`
}

type M = map[string]any

func str(m M, key string) string { s, _ := m[key].(string); return s }

func objs(v any) []M {
	var out []M
	list, _ := v.([]any)
	for _, item := range list {
		if m, ok := item.(map[string]any); ok {
			out = append(out, m)
		}
	}
	return out
}

func stringsOf(v any) []string {
	var out []string
	list, _ := v.([]any)
	for _, item := range list {
		if s, ok := item.(string); ok {
			out = append(out, s)
		}
	}
	return out
}

func stringMap(v any) map[string]string {
	m, ok := v.(map[string]any)
	if !ok || len(m) == 0 {
		return nil
	}
	out := make(map[string]string, len(m))
	for k, val := range m {
		if s, ok := val.(string); ok && s != "" {
			out[k] = s
		}
	}
	if len(out) == 0 {
		return nil
	}
	return out
}

func (o *Options) gate() string {
	if o.Gate != "" {
		return o.Gate
	}
	if envGate := os.Getenv("RK_GATE"); envGate != "" {
		return envGate
	}
	return "gate"
}

// call runs the gate and gives what it printed as one JSON document, if it printed one, with its exit code.
func (o *Options) call(args ...string) (M, int, error) {
	cmd := exec.Command(o.gate(), args...)
	var out bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, o.Err
	err := cmd.Run()
	code := 0
	if exit, ok := err.(*exec.ExitError); ok {
		code = exit.ExitCode()
	} else if err != nil {
		return nil, ExitDown, fmt.Errorf("the gate could not be started (%s): %v. Nothing is built without it", o.gate(), err)
	}
	var doc M
	if json.Unmarshal(bytes.TrimSpace(out.Bytes()), &doc) != nil {
		doc = nil
	}
	return doc, code, nil
}

// Head is the commit a revision names in the repository at root.
func Head(root, rev string) (string, error) {
	if rev == "" {
		rev = "HEAD"
	}
	out, err := exec.Command("git", "-C", root, "rev-parse", "--verify", rev+"^{commit}").Output()
	if err != nil {
		return "", fmt.Errorf("%q is not a commit of the repository at %s", rev, root)
	}
	return strings.TrimSpace(string(out)), nil
}

func (r *Result) take(job M) {
	r.Jobs = append(r.Jobs, job)
	if str(job, "status") != "pass" && r.Local == "pass" {
		r.Local = "fail"
		r.Reason = fmt.Sprintf("job %s of workspace %s: %s", str(job, "job"), str(job, "workspace"), str(job, "status"))
	}
	for _, step := range objs(job["steps"]) {
		status := str(step, "status")
		if dir := str(step, "artifacts"); dir != "" && (status == "pass" || status == "cached") {
			key := str(step, "key")
			if key == "" {
				key = filepath.Base(dir)
			}
			r.Outputs = append(r.Outputs, Output{
				Workspace: str(job, "workspace"),
				Step:      str(step, "name"),
				Key:       key,
				Dir:       dir,
				Sha256:    stringMap(step["sha256"]),
			})
		}
		if cache, ok := step["cache"].(map[string]any); ok {
			for _, u := range objs(cache["unexpected"]) {
				r.Anomalies = append(r.Anomalies, fmt.Sprintf("%s %s: %s (%s)", str(job, "workspace"), str(step, "name"), str(u, "crate"), str(u, "reason")))
			}
		}
	}
}

func (r *Result) dispatch(reply M) {
	d, ok := reply["dispatch"].(map[string]any)
	if !ok {
		r.CI = &CI{State: "not-dispatched", Reason: either(r.Reason != "", r.Reason, str(reply, "error"))}
		return
	}
	r.CI = &CI{Workflow: str(d, "workflow"), RequestID: str(d, "run_id"), Reason: str(d, "reason")}
	switch {
	case str(d, "status") == "dispatched" && d["reused"] == true:
		r.CI.State = "already-dispatched"
	case str(d, "status") == "dispatched":
		r.CI.State = "dispatched"
	default:
		r.CI.State = "not-dispatched"
		if r.CI.Reason == "" {
			r.CI.Reason = "the gate's dispatch ended as " + str(d, "status")
		}
		if r.Local == "pass" { // the local stages passed; the command as a whole did not do what was asked
			r.Reason = "CI was not started: " + r.CI.Reason
		}
	}
}

func either(cond bool, a, b string) string {
	if cond {
		return a
	}
	return b
}

func orCode(code, otherwise int) int {
	if code != 0 {
		return code
	}
	return otherwise
}

// Run is one command of the door: one request to the gate, followed to its end.
func Run(o Options) (Result, int) {
	res := Result{Command: o.To, Local: "pass"}
	stop := func(local, reason string, code int) (Result, int) {
		res.Local, res.Reason = local, reason
		if o.To == "ci" && res.CI == nil {
			res.CI = &CI{State: "not-dispatched", Reason: reason}
		}
		return res, code
	}
	sha, err := Head(o.Root, o.Commit)
	if err != nil {
		return stop("refused", err.Error(), ExitUsage)
	}
	res.Commit = sha
	// G16: enforce one wall-clock cap (<= 60 minutes) across the entire door command (run + wait + retry).
	timeout := o.TimeoutS
	if timeout <= 0 {
		timeout = 55 * 60
	}
	if timeout > MaxTimeoutS {
		return stop("refused", fmt.Sprintf("--timeout %ds exceeds G16's %ds (60-minute) cap", timeout, MaxTimeoutS), ExitUsage)
	}
	deadline := time.Now().Add(time.Duration(timeout) * time.Second)
	remaining := func() int {
		rem := int(time.Until(deadline).Seconds())
		if rem < 1 {
			return 0
		}
		return rem
	}
	baseArgs := func(rem int) []string {
		a := []string{o.Root, "--to", o.To, "--commit", sha, "--json", "--timeout", strconv.Itoa(rem)}
		for _, ws := range o.Workspaces {
			a = append(a, "--workspace", ws)
		}
		return a
	}
	if o.OneShot {
		if os.Getenv("GITHUB_ACTIONS") != "true" && os.Getenv("RIGHTKIT_ALLOW_ONESHOT") != "1" {
			return stop("refused", "--one-shot is refused on developer hosts (requires GITHUB_ACTIONS=true or RIGHTKIT_ALLOW_ONESHOT=1 so local builds never bypass the resident broker/budget)", ExitUsage)
		}
		if os.Getenv("GATE_HOME") == "" {
			return stop("refused", "--one-shot is for hosted CI and private cloud builders, which give the run a GATE_HOME of its own; none is set", ExitUsage)
		}
		reply, code, err := o.call(append([]string{"ci"}, baseArgs(remaining())...)...)
		if err != nil {
			return stop("gate-down", err.Error(), ExitDown)
		}
		return finish(o, res, reply, code)
	}
	for asked := 0; ; asked++ {
		rem := remaining()
		if rem == 0 {
			return stop("timeout", "exceeded wall-clock timeout budget", ExitTimeout)
		}
		reply, code, err := o.call(append([]string{"run"}, baseArgs(rem)...)...)
		switch {
		case err != nil:
			return stop("gate-down", err.Error(), ExitDown)
		case code == ExitDown:
			return stop("gate-down", "the gate service is not running, and nothing runs without it (gate serve, gate broker)", ExitDown)
		case code == ExitTimeout:
			return stop("timeout", "the gate did not answer in time; it names the request above, and `gate status <request>` gives its answer. Do not ask again", ExitTimeout)
		case reply == nil:
			return stop("refused", "the gate gave no answer that could be read; its own message is above", orCode(code, ExitUsage))
		}
		var waitFor []string
		switch str(reply, "status") {
		case "queued":
			for _, j := range objs(reply["jobs"]) {
				waitFor = append(waitFor, str(j, "job"))
			}
		case "busy":
			// The same request is already queued or running: it is watched, not asked for a second time.
			for _, held := range objs(reply["busy"]) {
				waitFor = append(waitFor, str(held, "job"))
			}
			if len(waitFor) == 0 {
				return finish(o, res, reply, code)
			}
		default:
			return finish(o, res, reply, code)
		}
		rem = remaining()
		if rem == 0 {
			return stop("timeout", "still waiting on "+strings.Join(waitFor, " ")+"; exceeded wall-clock timeout budget", ExitTimeout)
		}
		wait := append(append([]string{"wait"}, waitFor...), "--timeout", strconv.Itoa(rem))
		if _, waited, err := o.call(wait...); err != nil {
			return stop("gate-down", err.Error(), ExitDown)
		} else if waited == ExitTimeout {
			return stop("timeout", "still waiting on "+strings.Join(waitFor, " ")+"; `gate wait` them again, or `gate cancel` one by name", ExitTimeout)
		}
		results := []any{}
		for _, id := range waitFor {
			job, _, _ := o.call("status", id, "--json")
			if job == nil {
				job = M{"job": id, "status": "unknown"}
			}
			results = append(results, job)
		}
		reply["job_results"] = results
		if str(reply, "status") == "busy" && o.To == "ci" && asked == 0 {
			continue // the job that held the workspace has ended: the request is made once more, and now dispatches
		}
		reply["status"] = "waited"
		return finish(o, res, reply, ExitOK)
	}
}

// finish turns the gate's last answer into the door's.
func finish(o Options, res Result, reply M, code int) (Result, int) {
	if reply == nil {
		res.Local, res.Reason = "refused", "the gate gave no answer that could be read"
		if o.To == "ci" {
			res.CI = &CI{State: "not-dispatched", Reason: res.Reason}
		}
		return res, orCode(code, ExitUsage)
	}
	if classA, ok := reply["class_a"].(map[string]any); ok {
		res.ClassA = classA
	}
	res.Cached = stringsOf(reply["cached"])
	for _, key := range []string{"job_results", "results"} {
		for _, job := range objs(reply[key]) {
			res.take(job)
		}
	}
	// RR-1 (rustright fbd696b0 E2): cached workspaces carry
	// "stored": { "<workspace>": [{"step": "...", "class": "...", "folder": "...", "sha256": {"<rel>": "<hex>"}}] }.
	if storedMap, ok := reply["stored"].(map[string]any); ok {
		wsIDs := make([]string, 0, len(storedMap))
		for ws := range storedMap {
			wsIDs = append(wsIDs, ws)
		}
		sort.Strings(wsIDs)
		for _, ws := range wsIDs {
			for _, item := range objs(storedMap[ws]) {
				folder := str(item, "folder")
				if folder == "" {
					continue
				}
				res.Outputs = append(res.Outputs, Output{
					Workspace: ws,
					Step:      str(item, "step"),
					Class:     str(item, "class"),
					Key:       filepath.Base(folder),
					Dir:       folder,
					Sha256:    stringMap(item["sha256"]),
				})
			}
		}
	}
	exit := ExitOK
	switch status := either(str(reply, "final") != "", str(reply, "final"), str(reply, "status")); status {
	case "pass", "waited":
	case "class-a-failed":
		res.Local, res.Reason, exit = "fail", "Class A failed: nothing was compiled", ExitFailed
	case "fail":
		if res.Local == "pass" {
			res.Local, res.Reason = "fail", either(str(reply, "status") == "class-a-failed", "Class A failed: nothing was compiled", "a job failed")
		}
		exit = ExitFailed
	case "timeout":
		res.Local, res.Reason, exit = "timeout", "the gate stopped waiting for its jobs", ExitTimeout
	case "bad-config":
		res.Local, res.Reason, exit = "refused", "the step list has problems: "+strings.Join(stringsOf(reply["problems"]), "; "), ExitUsage
	case "pending", "refused", "dispatched":
		if res.Local == "pass" && o.To != "ci" {
			res.Local, res.Reason, exit = "refused", str(reply, "error"), ExitFailed
		}
	default:
		res.Local, res.Reason, exit = "refused", either(str(reply, "error") != "", str(reply, "error"), "the gate answered "+status), ExitUsage
	}
	if res.Local == "fail" && exit == ExitOK {
		exit = ExitFailed
	}
	if o.To == "ci" {
		if res.Local == "refused" && res.Reason == "" {
			res.Reason = str(reply, "error")
		}
		res.dispatch(reply)
		// #2245: a dispatched CI workflow has only started, NOT passed — never exit 0 so `rightkit ci && deploy` cannot mistake dispatch for a qualified pass.
		if res.CI.State == "not-dispatched" && exit == ExitOK {
			exit = ExitFailed
		} else if (res.CI.State == "dispatched" || res.CI.State == "already-dispatched") && exit == ExitOK {
			exit = ExitUsage
		}
	}
	return res, exit
}

// Print says what happened, for a person. A dispatch is never worded as a pass.
func Print(w io.Writer, r Result) {
	fmt.Fprintf(w, "commit %s\n", r.Commit)
	if c, ok := r.ClassA["counts"].(map[string]any); ok {
		fmt.Fprintf(w, "Class A: %v checks, %v reused, %v ran, %v failed\n", c["total"], c["cached"], c["ran"], c["failed"])
	}
	for _, check := range objs(r.ClassA["checks"]) {
		if str(check, "status") == "fail" {
			fmt.Fprintf(w, "  FAIL %s  log: %s\n", str(check, "id"), str(check, "log"))
			for _, line := range strings.Split(strings.TrimSpace(str(check, "tail")), "\n") {
				fmt.Fprintf(w, "       %s\n", line)
			}
		}
	}
	for _, ws := range r.Cached {
		fmt.Fprintf(w, "workspace %s: nothing to run, every step's stored pass still stands\n", ws)
	}
	for _, job := range r.Jobs {
		fmt.Fprintf(w, "workspace %s: job %s %s\n", str(job, "workspace"), str(job, "job"), str(job, "status"))
		for _, step := range objs(job["steps"]) {
			line := fmt.Sprintf("  %-8s %s", str(step, "status"), str(step, "name"))
			if cache, ok := step["cache"].(map[string]any); ok {
				line += fmt.Sprintf("  (%v compiled, %v reused)", cache["compiled"], cache["reused"])
			}
			fmt.Fprintln(w, line)
			if str(step, "status") == "fail" {
				fmt.Fprintf(w, "           log: %s\n", str(step, "log"))
			}
		}
	}
	for _, a := range r.Anomalies {
		fmt.Fprintf(w, "unexpected rebuild (recorded by the gate against RustRight; the build went on): %s\n", a)
	}
	switch r.Local {
	case "pass":
		fmt.Fprintf(w, "LOCAL: pass (%s)\n", map[string]string{"check": "Class A", "compile": "Class A, compile, tests", "ci": "Class A, compile, tests", "package": "Class A, compile, package, tests"}[r.Command])
	default:
		fmt.Fprintf(w, "LOCAL: %s: %s\n", r.Local, r.Reason)
	}
	if r.CI != nil {
		switch r.CI.State {
		case "dispatched":
			fmt.Fprintf(w, "CI: STARTED, NOT A RESULT. %s was asked to run for this commit (request %s). It has not passed until its run on GitHub says so.\n", r.CI.Workflow, r.CI.RequestID)
		case "already-dispatched":
			fmt.Fprintf(w, "CI: ALREADY STARTED for this commit (request %s), not started again. NOT A RESULT: see the run on GitHub.\n", r.CI.RequestID)
		default:
			fmt.Fprintf(w, "CI: NOT STARTED: %s\n", r.CI.Reason)
		}
	}
}
