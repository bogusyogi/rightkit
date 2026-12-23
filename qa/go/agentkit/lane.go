package agentkit

import (
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
)

// The shell has the lane's state directory as $0, then the shared parent, the
// number of directory names, the names and the command.
const mountScript = `target=$1; count=$2; shift 2
while [ "$count" -gt 0 ]; do
mkdir -p "$0/$1" "$target/$1"
mount --bind "$0/$1" "$target/$1"
shift; count=$((count-1))
done
exec "$@"`

type Isolation struct {
	Dir         string
	StateParent string
	Switch      bool
	UID, GID    int
}

type LaneOptions struct {
	Name         string
	Prompt       string
	Model        string
	Evidence     string
	Timeout      time.Duration
	Data         string
	SessionID    string
	OutName      string
	MaxBudgetUSD float64
	MaxTurns     int
	Toolset      *string
	Repo         string
	Binary       string
	Environ      []string
	Prepare      func(*exec.Cmd)
	Own          func(path string)
	Isolate      *Isolation
	Stdout       io.Writer
}

type LaneResult struct {
	Name            string   `json:"name"`
	Model           string   `json:"model"`
	RC              any      `json:"rc"`
	WallSecs        float64  `json:"wall_s"`
	Binary          string   `json:"binary"`
	MaxBudgetUSD    float64  `json:"max_budget_usd"`
	MaxTurns        int      `json:"max_turns"`
	WriteFenceGlobs int      `json:"write_fence_globs"`
	PromptFile      string   `json:"prompt_file"`
	PromptSHA256    string   `json:"prompt_sha256"`
	Started         string   `json:"started"`
	CostUSD         *float64 `json:"cost_usd"`
}

func LaneKey(environ []string) (string, error) {
	lookup := func(name string) string {
		for i := len(environ) - 1; i >= 0; i-- {
			if value, ok := strings.CutPrefix(environ[i], name+"="); ok {
				return strings.TrimSpace(value)
			}
		}
		return ""
	}
	for _, name := range product.KeyVariables {
		if value := lookup(name); value != "" {
			return value, nil
		}
	}
	return "", fmt.Errorf("lane: no %s in the environment", strings.Join(product.KeyVariables, " or "))
}

func installRouterConfig(repo string) error {
	if err := os.MkdirAll(filepath.Join(repo, product.ProjectDir), 0o755); err != nil {
		return err
	}
	source := filepath.Join(repo, filepath.FromSlash(product.RouterSource))
	destination := filepath.Join(repo, product.ProjectDir, "config.toml")
	want, err := os.ReadFile(source)
	if err != nil {
		return err
	}
	if have, err := os.ReadFile(destination); err == nil && bytes.Equal(have, want) {
		return nil
	}
	temporary := filepath.Join(repo, product.ProjectDir, fmt.Sprintf(".config.toml.%d", os.Getpid()))
	if err := os.WriteFile(temporary, want, 0o644); err != nil {
		return err
	}
	return os.Rename(temporary, destination)
}

func gzipInPlace(path string) error {
	data, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	var buffer bytes.Buffer
	writer := gzip.NewWriter(&buffer)
	writer.Write(data)
	writer.Close()
	if err := os.WriteFile(path+".gz", buffer.Bytes(), 0o644); err != nil {
		return err
	}
	return os.Remove(path)
}

func chownIfSwitched(isolation *Isolation, path string) {
	if isolation != nil && isolation.Switch {
		filepath.Walk(path, func(entry string, _ os.FileInfo, err error) error {
			if err == nil {
				os.Lchown(entry, isolation.UID, isolation.GID)
			}
			return nil
		})
	}
}

func prepareIsolation(isolation *Isolation) error {
	for _, name := range product.StateDirs {
		if err := os.MkdirAll(filepath.Join(isolation.Dir, name), 0o755); err != nil {
			return err
		}
	}
	chownIfSwitched(isolation, isolation.Dir)
	for _, name := range product.StateDirs {
		directory := filepath.Join(isolation.StateParent, name)
		if _, err := os.Stat(directory); err == nil {
			continue
		}
		if err := os.MkdirAll(directory, 0o755); err != nil {
			return err
		}
		chownIfSwitched(isolation, directory)
	}
	return nil
}

func wrapIsolated(isolation *Isolation, argv []string) []string {
	wrapped := []string{"unshare", "--mount", "--propagation", "private", "bash", "-c", mountScript, isolation.Dir, isolation.StateParent,
		strconv.Itoa(len(product.StateDirs))}
	wrapped = append(wrapped, product.StateDirs...)
	if isolation.Switch {
		wrapped = append(wrapped, "setpriv", "--reuid", strconv.Itoa(isolation.UID), "--regid", strconv.Itoa(isolation.GID), "--clear-groups", "--")
	}
	return append(wrapped, argv...)
}

func RunLane(opts LaneOptions) (LaneResult, int, error) {
	model, known := product.Models[opts.Model]
	if !known {
		return LaneResult{}, 2, fmt.Errorf("argument --model: invalid choice: '%s' (choose from %s)", opts.Model, modelChoices())
	}
	toolset := ""
	if opts.Toolset != nil {
		toolset = *opts.Toolset
	} else {
		toolset = product.Toolsets[opts.Model]
	}
	key, err := LaneKey(opts.Environ)
	if err != nil {
		return LaneResult{}, 1, err
	}
	out := filepath.Join(opts.Evidence, opts.Name)
	if opts.OutName != "" {
		out = filepath.Join(opts.Evidence, opts.OutName)
	}
	if err := os.MkdirAll(out, 0o755); err != nil {
		return LaneResult{}, 1, err
	}
	if err := installRouterConfig(opts.Repo); err != nil {
		return LaneResult{}, 1, err
	}
	promptBytes, err := os.ReadFile(opts.Prompt)
	if err != nil {
		return LaneResult{}, 1, err
	}
	prompt := string(promptBytes)
	argv := append([]string{opts.Binary}, product.RunArguments...)
	argv = append(argv, "--model", fmt.Sprintf("%s%s::%s", product.RoutePrefix, opts.Model, model))
	if opts.SessionID != "" {
		argv = append(argv, "--session-id", opts.SessionID)
	}
	if opts.MaxBudgetUSD > 0 {
		argv = append(argv, "--max-budget-usd", strconv.FormatFloat(opts.MaxBudgetUSD, 'f', -1, 64))
	}
	if opts.MaxTurns > 0 {
		argv = append(argv, "--max-turns", strconv.Itoa(opts.MaxTurns))
	}
	if toolset != "" {
		argv = append(argv, product.ToolsetFlag, toolset)
	}
	data := opts.Data
	if data == "" && opts.Isolate != nil {
		data = opts.Isolate.Dir
	}
	if data == "" {
		home, _ := os.UserHomeDir()
		data = filepath.Join(home, ".local", "share")
	}
	fence, err := WriteFence(opts.Prompt, data)
	if err != nil {
		return LaneResult{}, 1, err
	}
	argv = append(argv, prompt)
	if opts.Own != nil {
		opts.Own(opts.Repo)
	}
	if opts.Isolate != nil {
		if err := prepareIsolation(opts.Isolate); err != nil {
			return LaneResult{}, 1, err
		}
		argv = wrapIsolated(opts.Isolate, argv)
	}
	streamFile, err := os.Create(filepath.Join(out, "stream.jsonl"))
	if err != nil {
		return LaneResult{}, 1, err
	}
	stderrFile, err := os.Create(filepath.Join(out, "stderr.txt"))
	if err != nil {
		streamFile.Close()
		return LaneResult{}, 1, err
	}
	cmd := exec.Command(argv[0], argv[1:]...)
	cmd.Dir = opts.Repo
	cmd.Env = append(append([]string{}, opts.Environ...), product.KeyVariables[0]+"="+key)
	cmd.Stdout, cmd.Stderr = streamFile, stderrFile
	if opts.Prepare != nil {
		opts.Prepare(cmd)
	}
	timeout := opts.Timeout
	if timeout == 0 {
		timeout = 7200 * time.Second
	}
	start := time.Now()
	code, timedOut, runErr := RunSampled(cmd, filepath.Join(out, "resources"), 2*time.Second, timeout, stderrFile)
	streamFile.Close()
	stderrFile.Close()
	if runErr != nil {
		return LaneResult{}, 1, runErr
	}
	var rc any = code
	if timedOut {
		rc = "timeout"
	}
	wall := float64(int(time.Since(start).Seconds()*10+0.5)) / 10
	for _, big := range []string{filepath.Join(out, "stream.jsonl"), filepath.Join(out, "resources", "samples.jsonl")} {
		if info, err := os.Stat(big); err == nil && info.Size() > 10*1024*1024 {
			gzipInPlace(big)
		}
	}
	ledgerRoot := data
	WriteLedger([]string{ledgerRoot}, LedgerOptions{JSON: filepath.Join(out, "ledger.json"), Markdown: filepath.Join(out, "ledger.md"), Label: opts.Name}, nil)
	digest := sha256.Sum256(promptBytes)
	result := LaneResult{Name: opts.Name, Model: model, RC: rc, WallSecs: wall, Binary: opts.Binary,
		MaxBudgetUSD: opts.MaxBudgetUSD, MaxTurns: opts.MaxTurns, WriteFenceGlobs: fence, PromptFile: opts.Prompt,
		PromptSHA256: hex.EncodeToString(digest[:]), Started: start.UTC().Format("2006-01-02T15:04:05Z")}
	if ledger, err := os.ReadFile(filepath.Join(out, "ledger.json")); err == nil {
		var parsed struct {
			Summary struct {
				Total struct {
					Cost *float64 `json:"cost_usd"`
				} `json:"total"`
			} `json:"summary"`
		}
		if json.Unmarshal(ledger, &parsed) == nil {
			result.CostUSD = parsed.Summary.Total.Cost
		}
	}
	if err := os.WriteFile(filepath.Join(out, "result.json"), jsonIndentOne(result), 0o644); err != nil {
		return result, 1, err
	}
	if opts.Stdout != nil {
		encoded, _ := json.Marshal(result)
		opts.Stdout.Write(append(encoded, '\n'))
	}
	if code == 0 && !timedOut {
		return result, 0, nil
	}
	return result, 1, nil
}

type LaneEnvironment struct {
	Repo        string
	Binary      string
	Environ     []string
	IsoRoot     string
	StateParent string
	Switch      bool
	UID, GID    int
	Prepare     func(*exec.Cmd)
	Own         func(path string)
}

func (e LaneEnvironment) isolation(name string) *Isolation {
	if e.IsoRoot == "" {
		return nil
	}
	return &Isolation{Dir: filepath.Join(e.IsoRoot, name), StateParent: e.StateParent, Switch: e.Switch, UID: e.UID, GID: e.GID}
}

func (e LaneEnvironment) options(name, prompt string) LaneOptions {
	budget, turns := product.DefaultBudget, product.DefaultTurns
	for _, entry := range e.Environ {
		if value, ok := strings.CutPrefix(entry, product.BudgetVariable+"="); ok {
			if parsed, err := strconv.ParseFloat(value, 64); err == nil {
				budget = parsed
			}
		}
		if value, ok := strings.CutPrefix(entry, product.TurnsVariable+"="); ok {
			if parsed, err := strconv.Atoi(value); err == nil {
				turns = parsed
			}
		}
	}
	return LaneOptions{Name: name, Prompt: prompt, Model: product.DefaultModel, Evidence: lanesDir(e.Repo),
		MaxBudgetUSD: budget, MaxTurns: turns, Repo: e.Repo, Binary: e.Binary, Environ: e.Environ, Prepare: e.Prepare, Own: e.Own, Isolate: e.isolation(name)}
}

func (e LaneEnvironment) LaneMain(args []string, stdout, stderr io.Writer) int {
	spec := argSpec{values: map[string]bool{"--model": true, "--evidence": true, "--timeout": true, "--data": true, "--session-id": true,
		"--out-name": true, "--max-budget-usd": true, "--max-turns": true, "--toolset": true}}
	parsedArgs, err := parseArguments(spec, args)
	if err == nil && len(parsedArgs.positional) != 2 {
		err = fmt.Errorf("the following arguments are required: name, prompt")
	}
	if err != nil {
		fmt.Fprintf(stderr, "lane: error: %v\n", err)
		return 2
	}
	opts := e.options(parsedArgs.positional[0], parsedArgs.positional[1])
	opts.Stdout = stdout
	if parsedArgs.has("--model") {
		opts.Model = parsedArgs.values["--model"]
	}
	for name, target := range map[string]*string{"--evidence": &opts.Evidence, "--data": &opts.Data, "--session-id": &opts.SessionID, "--out-name": &opts.OutName} {
		if parsedArgs.has(name) {
			*target = parsedArgs.values[name]
		}
	}
	if parsedArgs.has("--toolset") {
		toolset := parsedArgs.values["--toolset"]
		opts.Toolset = &toolset
	}
	var parseErr error
	if seconds, err := parsedArgs.integer("--timeout", 7200); err != nil {
		parseErr = err
	} else {
		opts.Timeout = time.Duration(seconds) * time.Second
	}
	if budget, err := parsedArgs.float("--max-budget-usd", opts.MaxBudgetUSD); err != nil {
		parseErr = err
	} else {
		opts.MaxBudgetUSD = budget
	}
	if turns, err := parsedArgs.integer("--max-turns", opts.MaxTurns); err != nil {
		parseErr = err
	} else {
		opts.MaxTurns = turns
	}
	if parseErr != nil {
		fmt.Fprintf(stderr, "lane: error: %v\n", parseErr)
		return 2
	}
	_, code, err := RunLane(opts)
	if err != nil {
		fmt.Fprintln(stderr, err)
	}
	return code
}

func readJobs(path string) ([][]string, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	var jobs [][]string
	for _, line := range strings.Split(string(data), "\n") {
		trimmed := strings.TrimSpace(line)
		if trimmed == "" || strings.HasPrefix(trimmed, "#") {
			continue
		}
		jobs = append(jobs, strings.Fields(trimmed))
	}
	return jobs, nil
}

func (e LaneEnvironment) Wave(jobsFile string, slots int, stdout io.Writer) error {
	wave := strings.TrimSuffix(filepath.Base(jobsFile), filepath.Ext(jobsFile))
	evidence := lanesDir(e.Repo, wave)
	isoRoot := filepath.Join(e.IsoRoot, wave)
	if err := os.MkdirAll(evidence, 0o755); err != nil {
		return err
	}
	jobs, err := readJobs(jobsFile)
	if err != nil {
		return err
	}
	if slots < 1 {
		slots = 1
	}
	waveEnv := e
	waveEnv.IsoRoot = isoRoot
	semaphore := make(chan struct{}, slots)
	var group sync.WaitGroup
	for _, job := range jobs {
		if len(job) < 3 {
			continue
		}
		group.Add(1)
		semaphore <- struct{}{}
		go func(name, model, prompt string) {
			defer group.Done()
			defer func() { <-semaphore }()
			logFile, err := os.Create(filepath.Join(evidence, name+".log"))
			if err != nil {
				return
			}
			defer logFile.Close()
			opts := waveEnv.options(name, prompt)
			opts.Model, opts.Evidence, opts.Stdout = model, evidence, logFile
			if _, _, err := RunLane(opts); err != nil {
				fmt.Fprintln(logFile, err)
			}
		}(job[0], job[1], job[2])
	}
	group.Wait()
	if _, err := WriteLedger([]string{isoRoot}, LedgerOptions{JSON: filepath.Join(evidence, "wave-ledger.json"),
		Markdown: filepath.Join(evidence, "wave-ledger.md"), Label: wave}, nil); err != nil {
		return err
	}
	fmt.Fprintf(stdout, "wave %s done\n", wave)
	return nil
}

func (e LaneEnvironment) FixRound(wave string, round string, lanes []string, stdout io.Writer) error {
	evidence := lanesDir(e.Repo, wave)
	isoRoot := filepath.Join(e.IsoRoot, wave)
	waveEnv := e
	waveEnv.IsoRoot = isoRoot
	sessions := map[string]string{}
	for _, lane := range lanes {
		first, err := firstLine(filepath.Join(evidence, lane, "stream.jsonl"))
		if err != nil {
			return err
		}
		var head struct {
			SessionID string `json:"session_id"`
		}
		if err := json.Unmarshal([]byte(first), &head); err != nil || head.SessionID == "" {
			return fmt.Errorf("fixround: no session_id on the first line of %s/%s/stream.jsonl", evidence, lane)
		}
		sessions[lane] = head.SessionID
	}
	var group sync.WaitGroup
	for _, lane := range lanes {
		group.Add(1)
		go func(lane string) {
			defer group.Done()
			logFile, err := os.Create(filepath.Join(evidence, fmt.Sprintf("%s-fix%s.log", lane, round)))
			if err != nil {
				return
			}
			defer logFile.Close()
			prompt := promptsDir(e.Repo, wave+"fix", lane+".prompt")
			opts := waveEnv.options(lane, prompt)
			opts.Model, opts.Evidence, opts.SessionID, opts.OutName, opts.Stdout = product.DefaultModel, evidence, sessions[lane], fmt.Sprintf("%s-fix%s", lane, round), logFile
			if _, _, err := RunLane(opts); err != nil {
				fmt.Fprintln(logFile, err)
			}
		}(lane)
	}
	group.Wait()
	fmt.Fprintf(stdout, "fixround %s %s done\n", wave, round)
	return nil
}

func firstLine(path string) (string, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return "", err
	}
	line, _, _ := strings.Cut(string(data), "\n")
	return line, nil
}

func repoPath(repo, relative string, more ...string) string {
	return filepath.Join(append([]string{repo, filepath.FromSlash(relative)}, more...)...)
}

func lanesDir(repo string, more ...string) string {
	return repoPath(repo, product.LanesDir, more...)
}

func promptsDir(repo string, more ...string) string {
	return repoPath(repo, product.PromptsDir, more...)
}

func modelChoices() string {
	var names []string
	for name := range product.Models {
		names = append(names, "'"+name+"'")
	}
	sort.Strings(names)
	return strings.Join(names, ", ")
}
