package dogfood

import (
	"bufio"
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"time"
)

var (
	RecordLine    = regexp.MustCompile(`^(PASS|FAIL|SKIP)\s+(\w+)(.*)$`)
	RecordSummary = regexp.MustCompile(`(?m)^(\d+) of (\d+) journeys passed, (\d+) skipped, (\d+) failed$`)
	macTopLevel   = regexp.MustCompile(`top-level commands: (\d+); subcommands: (\d+)`)
	macHelped     = regexp.MustCompile(`--help checks passed: (\d+); commands run for real: (\d+)`)
	macFailures   = regexp.MustCompile(`(\d+) failure\(s\)`)
	macOperation  = regexp.MustCompile(`"operationId"\s*:\s*"([^"]+)"`)
)

type ShResult struct {
	RC    int
	HasRC bool
	Out   string
	Err   string
}

type ShOptions struct {
	Dir     string
	Env     []string
	Timeout time.Duration
	OKCodes []int
	NoOK    bool
}

type MacRun struct {
	Out         string
	FailedSteps []string
	Notes       []string
}

func (r *MacRun) StepFailed(step, why string) {
	r.FailedSteps = append(r.FailedSteps, step+": "+why)
}

func (r *MacRun) Sh(step string, argv []string, opts ShOptions) ShResult {
	if opts.Timeout == 0 {
		opts.Timeout = 600 * time.Second
	}
	started := time.Now()
	ctx, cancel := context.WithTimeout(context.Background(), opts.Timeout)
	defer cancel()
	cmd := exec.CommandContext(ctx, argv[0], argv[1:]...)
	cmd.Dir = opts.Dir
	cmd.Env = opts.Env
	var stdout, stderr bytes.Buffer
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	cmd.WaitDelay = 10 * time.Second
	err := cmd.Run()
	result := ShResult{Out: stdout.String(), Err: stderr.String()}
	var exit *exec.ExitError
	switch {
	case err == nil:
		result.HasRC = true
	case ctx.Err() == context.DeadlineExceeded:
		result.Err += fmt.Sprintf("\n[timed out after %ds]", int(opts.Timeout.Seconds()))
	case errors.Is(err, exec.ErrWaitDelay):
		// The step exited 0; a child it left behind still holds the output pipes past WaitDelay.
		// The step ran and its output stands.
		result.HasRC = true
	case asExit(err, &exit):
		result.RC, result.HasRC = exit.ExitCode(), true
	default:
		result.Out, result.Err = "", fmt.Sprintf("[could not run: %v]", err)
	}
	cwd := opts.Dir
	if cwd == "" {
		cwd, _ = os.Getwd()
	}
	rcText := "None"
	if result.HasRC {
		rcText = strconv.Itoa(result.RC)
	}
	log := fmt.Sprintf("$ %s\n[cwd %s] [%.1fs]\n--- exit code: %s\n--- stdout\n%s\n--- stderr\n%s\n",
		strings.Join(argv, " "), cwd, time.Since(started).Seconds(), rcText, result.Out, result.Err)
	os.WriteFile(filepath.Join(r.Out, step+".log"), []byte(log), 0o644)
	if !result.HasRC {
		why := "could not run"
		if lines := strings.Split(strings.TrimSpace(result.Err), "\n"); strings.TrimSpace(result.Err) != "" {
			why = lines[len(lines)-1]
		}
		r.StepFailed(step, why)
	} else if !opts.NoOK {
		allowed := opts.OKCodes
		if allowed == nil {
			allowed = []int{0}
		}
		ok := false
		for _, code := range allowed {
			if code == result.RC {
				ok = true
			}
		}
		if !ok {
			r.Notes = append(r.Notes, fmt.Sprintf("%s exited %d", step, result.RC))
		}
	}
	return result
}

func asExit(err error, target **exec.ExitError) bool {
	exit, ok := err.(*exec.ExitError)
	if ok {
		*target = exit
	}
	return ok
}

func Sha256OfFile(path string) (string, error) {
	file, err := os.Open(path)
	if err != nil {
		return "", err
	}
	defer file.Close()
	hash := sha256.New()
	if _, err := io.Copy(hash, file); err != nil {
		return "", err
	}
	return hex.EncodeToString(hash.Sum(nil)), nil
}

func Inside(child, parent string) bool {
	return within(resolvePath(child), resolvePath(parent))
}

func (r *MacRun) ProcLines(step string, ownPID int) []string {
	var lines []string
	for _, pattern := range product.ProcessPatterns {
		result := r.Sh(step+"-"+pattern, []string{"pgrep", "-fl", pattern}, ShOptions{OKCodes: []int{0, 1}})
		for _, line := range strings.Split(result.Out, "\n") {
			fields := strings.Fields(line)
			pid := ""
			if len(fields) > 0 {
				pid = fields[0]
			}
			if pid == strconv.Itoa(ownPID) || containsString(lines, line) || strings.TrimSpace(line) == "" {
				continue
			}
			lines = append(lines, line)
		}
	}
	sort.SliceStable(lines, func(i, j int) bool { return procPID(lines[i]) < procPID(lines[j]) })
	return lines
}

func procPID(line string) int {
	fields := strings.Fields(line)
	if len(fields) > 0 {
		if pid, err := strconv.Atoi(fields[0]); err == nil {
			return pid
		}
	}
	return 0
}

func containsString(items []string, value string) bool {
	for _, item := range items {
		if item == value {
			return true
		}
	}
	return false
}

func DataListing(root string) string {
	if _, err := os.Stat(root); err != nil {
		return fmt.Sprintf("absent: %s\n", root)
	}
	var rows []string
	filepath.WalkDir(root, func(path string, entry fs.DirEntry, err error) error {
		if err != nil || path == root {
			return nil
		}
		mtime := int64(-1)
		if info, infoErr := os.Lstat(path); infoErr == nil {
			mtime = info.ModTime().UnixNano()
		}
		relative, _ := filepath.Rel(root, path)
		rows = append(rows, fmt.Sprintf("%d\t%s", mtime, relative))
		return nil
	})
	sort.Strings(rows)
	return strings.Join(rows, "\n") + "\n"
}

func pyQuote(text string) string {
	if !strings.Contains(text, "'") {
		return "'" + text + "'"
	}
	return `"` + text + `"`
}

func DiffLines(before, after []string) string {
	var gone, added []string
	for _, line := range before {
		if !containsString(after, line) {
			gone = append(gone, line)
		}
	}
	for _, line := range after {
		if !containsString(before, line) {
			added = append(added, line)
		}
	}
	if len(gone) == 0 && len(added) == 0 {
		return "no difference"
	}
	var parts []string
	for _, line := range gone {
		parts = append(parts, "gone "+pyQuote(line))
	}
	for _, line := range added {
		parts = append(parts, "new "+pyQuote(line))
	}
	return strings.Join(parts, "; ")
}

func (r *MacRun) CountOpenAPI(engine string) (int, bool) {
	sandbox := filepath.Join(r.Out, "openapi-sandbox")
	home, workspace := filepath.Join(sandbox, "home"), filepath.Join(sandbox, "ws")
	os.MkdirAll(home, 0o755)
	os.MkdirAll(workspace, 0o755)
	pathEnv := os.Getenv("PATH")
	if pathEnv == "" {
		pathEnv = "/usr/bin:/bin"
	}
	env := []string{"PATH=" + pathEnv, "HOME=" + home, "XDG_CONFIG_HOME=" + filepath.Join(home, ".config"),
		"XDG_DATA_HOME=" + filepath.Join(home, ".local/share"), "XDG_CACHE_HOME=" + filepath.Join(home, ".cache"), "TERM=xterm-256color"}
	listener, err := freeLoopbackPort()
	if err != nil {
		r.StepFailed("openapi-count", err.Error())
		return 0, false
	}
	outfile := filepath.Join(r.Out, "openapi-daemon.out")
	argv := []string{engine, "serve", "--port", strconv.Itoa(listener), "--db", filepath.Join(sandbox, "daemon.db")}
	log := filepath.Join(r.Out, "openapi-count.log")
	pid := 0
	var cmd *exec.Cmd
	defer func() {
		stop := exec.Command(engine, "stop", "--yes")
		stop.Dir, stop.Env = workspace, env
		runWithin(stop, 30*time.Second)
		if pid > 0 {
			if process, findErr := os.FindProcess(pid); findErr == nil {
				process.Kill()
			}
		} else if cmd != nil && cmd.Process != nil {
			// No startup line gave the daemon's pid: the process the run started is killed itself.
			cmd.Process.Kill()
		}
	}()
	out, err := os.Create(outfile)
	if err != nil {
		os.WriteFile(log, []byte(fmt.Sprintf("openapi count failed: %v\n", err)), 0o644)
		r.StepFailed("openapi-count", err.Error())
		return 0, false
	}
	cmd = exec.Command(argv[0], argv[1:]...)
	cmd.Dir, cmd.Env, cmd.Stdout = workspace, env, out
	if err := cmd.Start(); err != nil {
		out.Close()
		os.WriteFile(log, []byte(fmt.Sprintf("openapi count failed: %v\n", err)), 0o644)
		r.StepFailed("openapi-count", err.Error())
		return 0, false
	}
	out.Close()
	exited := make(chan struct{})
	go func() { cmd.Wait(); close(exited) }()
	var info struct {
		Pid   int    `json:"Pid"`
		Port  int    `json:"Port"`
		Token string `json:"Token"`
	}
	deadline := time.Now().Add(30 * time.Second)
	found := false
	for time.Now().Before(deadline) && !found {
		data, _ := os.ReadFile(outfile)
		if text := strings.TrimSpace(string(data)); text != "" {
			first, _, _ := strings.Cut(text, "\n")
			if json.Unmarshal([]byte(first), &info) == nil && info.Port != 0 {
				found = true
				break
			}
		}
		select {
		case <-exited:
			deadline = time.Now()
		case <-time.After(200 * time.Millisecond):
		}
	}
	if !found {
		code := "None"
		if cmd.ProcessState != nil {
			code = strconv.Itoa(cmd.ProcessState.ExitCode())
		}
		os.WriteFile(log, []byte(fmt.Sprintf("$ %s\ndaemon printed no startup line; exit %s\n", strings.Join(argv, " "), code)), 0o644)
		r.StepFailed("openapi-count", "daemon gave no startup line")
		return 0, false
	}
	pid = info.Pid
	request, _ := http.NewRequest("GET", fmt.Sprintf("http://127.0.0.1:%d%s", info.Port, product.ContractPath), nil)
	request.Header.Set("Authorization", "Bearer "+info.Token)
	client := &http.Client{Timeout: 30 * time.Second}
	response, err := client.Do(request)
	if err != nil {
		os.WriteFile(log, []byte(fmt.Sprintf("openapi count failed: %v\n", err)), 0o644)
		r.StepFailed("openapi-count", err.Error())
		return 0, false
	}
	defer response.Body.Close()
	data, _ := io.ReadAll(response.Body)
	body := string(data)
	var ids []string
	distinct := map[string]bool{}
	for _, match := range macOperation.FindAllStringSubmatch(body, -1) {
		ids = append(ids, match[1])
		distinct[match[1]] = true
	}
	os.WriteFile(log, []byte(fmt.Sprintf("$ GET %s on %s serve\n--- status: %d\n--- bytes: %d\n--- operationId occurrences: %d (distinct %d)\n",
		product.ContractPath, argv[0], response.StatusCode, len(body), len(ids), len(distinct))), 0o644)
	if response.StatusCode != 200 || len(ids) == 0 {
		r.StepFailed("openapi-count", fmt.Sprintf("status %d, %d operationIds", response.StatusCode, len(ids)))
		return 0, false
	}
	return len(distinct), true
}

func runWithin(cmd *exec.Cmd, timeout time.Duration) {
	if cmd.Start() != nil {
		return
	}
	done := make(chan struct{})
	go func() { cmd.Wait(); close(done) }()
	select {
	case <-done:
	case <-time.After(timeout):
		cmd.Process.Kill()
	}
}

func freeLoopbackPort() (int, error) {
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return 0, err
	}
	defer listener.Close()
	return listener.Addr().(*net.TCPAddr).Port, nil
}

func SecretScan(out string) (int, string) {
	count := 0
	var detail []string
	leaks := 0
	filepath.WalkDir(out, func(path string, entry fs.DirEntry, err error) error {
		if err != nil || entry.IsDir() {
			return nil
		}
		if data, readErr := os.ReadFile(path); readErr == nil {
			leaks += len(product.KeyPattern.FindAll(data, -1))
		}
		return nil
	})
	count += leaks
	detail = append(detail, fmt.Sprintf("grep -r -E '%s': %d", product.KeyPattern.String(), leaks))
	key := strings.TrimSpace(os.Getenv(product.KeyVariable))
	if key != "" {
		literal := 0
		filepath.WalkDir(out, func(path string, entry fs.DirEntry, err error) error {
			if err != nil || entry.IsDir() {
				return nil
			}
			if data, readErr := os.ReadFile(path); readErr == nil {
				literal += bytes.Count(data, []byte(key))
			}
			return nil
		})
		count += literal
		detail = append(detail, fmt.Sprintf("literal %s value: %d", product.KeyVariable, literal))
	} else {
		detail = append(detail, product.KeyVariable+" not set: literal scan not run")
	}
	return count, strings.Join(detail, "; ")
}

type CaseStatus struct {
	Case   string
	Result string
}

func Cell(results []CaseStatus, need []string) (string, string) {
	status := map[string]string{}
	for _, item := range results {
		status[item.Case] = item.Result
	}
	var parts []string
	for _, key := range need {
		value := status[key]
		if value == "" {
			value = "NOT RUN"
		}
		parts = append(parts, key+"="+value)
	}
	ids := strings.Join(parts, ", ")
	for _, key := range need {
		if status[key] == "FAIL" {
			return "FAIL", ids
		}
	}
	allPass := true
	for _, key := range need {
		if status[key] != "PASS" {
			allPass = false
		}
	}
	if allPass {
		return "PASS", ids
	}
	return "BLOCKED", ids
}

type MacJourney struct {
	Name    string
	Outcome string
	Detail  string
}

type MacSmokeRow struct {
	Name   string
	Result string
	Issue  string
}

type MacMatrixRow struct {
	Cell   string
	Result string
	Cases  string
}

type MacRecordInput struct {
	RunID       string
	Stamp       string
	Started     time.Time
	Finished    time.Time
	BuildSHA    string
	Digest      string
	Version     string
	Engine      string
	SwLine      string
	Arch        string
	Shell       string
	TermProgram string
	Smoke       []MacSmokeRow
	Journeys    []MacJourney
	Summary     string
	TrustNote   string
	CliTotal    int
	CliKnown    bool
	CliHelped   int
	CliExercise int
	SweepFail   int
	SweepKnown  bool
	OpsTotal    int
	OpsKnown    bool
	Before      []string
	After       []string
	DataDiff    string
	Leaks       int
	LeakDetail  string
	Out         string
}

type MacRecord struct {
	Rows    []MacMatrixRow
	Record  [][2]string
	Verdict string
}

func tally(items []CaseStatus) map[string]int {
	counts := map[string]int{"PASS": 0, "FAIL": 0, "BLOCKED": 0, "UNSUPPORTED": 0, "NOT RUN": 0}
	for _, item := range items {
		counts[item.Result]++
	}
	return counts
}

func journeyMap(journeys []MacJourney) map[string]MacJourney {
	out := map[string]MacJourney{}
	for _, journey := range journeys {
		out[journey.Name] = journey
	}
	return out
}

func BuildMacRecord(in MacRecordInput, failedSteps []string) MacRecord {
	words := product.Mac
	journeys := journeyMap(in.Journeys)
	smoke := map[string]MacSmokeRow{}
	var smokeKeys []string
	for _, row := range in.Smoke {
		smoke[row.Name] = row
		smokeKeys = append(smokeKeys, row.Name)
	}
	for _, name := range words.SmokeCases {
		if _, supplied := smoke[name]; !supplied {
			// A required case the run did not supply is NOT RUN, and it counts against the record.
			smoke[name] = MacSmokeRow{Name: name, Result: "NOT RUN"}
			smokeKeys = append(smokeKeys, name)
		}
	}
	var smokeResults []CaseStatus
	for _, name := range words.SmokeCases {
		smokeResults = append(smokeResults, CaseStatus{name, smoke[name].Result})
	}
	var rows []MacMatrixRow
	var daemonHits []MacJourney
	for _, journey := range in.Journeys {
		if containsAnyOf(journey.Name, words.DaemonJourneys) {
			daemonHits = append(daemonHits, journey)
		}
	}
	dStatus, dIDs := Cell(smokeResults, []string{words.DaemonCase})
	if len(daemonHits) == 0 {
		dStatus, dIDs = "BLOCKED", dIDs+"; no journey named "+strings.Join(words.DaemonJourneys, " or ")+" ran"
	} else {
		var hits []string
		anyFail, anyNotPass := false, false
		for _, hit := range daemonHits {
			hits = append(hits, hit.Name+"="+hit.Outcome)
			if hit.Outcome == "FAIL" {
				anyFail = true
			}
			if hit.Outcome != "PASS" {
				anyNotPass = true
			}
		}
		dIDs += "; " + strings.Join(hits, ", ")
		if anyFail {
			dStatus = "FAIL"
		} else if dStatus == "PASS" && anyNotPass {
			dStatus = "BLOCKED"
		}
	}
	rows = append(rows, MacMatrixRow{words.DaemonCell, dStatus, dIDs})

	hStatus, hIDs := Cell(smokeResults, []string{words.HumanCase})
	if !in.CliKnown {
		if hStatus != "FAIL" {
			hStatus = "BLOCKED"
		}
		hIDs += "; " + words.SweepJourney + "=NOT MEASURED"
	} else {
		sweepFailures := 0
		if in.SweepKnown {
			sweepFailures = in.SweepFail
		}
		hIDs += fmt.Sprintf("; %s=%d failures, %d/%d helped, %d run for real", words.SweepJourney, sweepFailures, in.CliHelped, in.CliTotal, in.CliExercise)
		if sweepFailures != 0 {
			hStatus = "FAIL"
		}
	}
	rows = append(rows, MacMatrixRow{words.HumanCell, hStatus, hIDs})
	status, ids := Cell(smokeResults, []string{words.PipeCase})
	rows = append(rows, MacMatrixRow{words.PipeCell, status, ids})
	status, ids = Cell(smokeResults, []string{words.PTYCase})
	rows = append(rows, MacMatrixRow{words.PTYCell, status, ids})

	tuiMain := "NOT RUN"
	if journey, ok := journeys[words.TUIJourney]; ok {
		tuiMain = journey.Outcome
	}
	var tuiPass, tuiFail, tuiSkip []string
	for _, journey := range in.Journeys {
		if !hasAnyPrefix(journey.Name, words.TUIPrefixes) {
			continue
		}
		switch journey.Outcome {
		case "PASS":
			tuiPass = append(tuiPass, journey.Name)
		case "FAIL":
			tuiFail = append(tuiFail, journey.Name)
		case "SKIP":
			tuiSkip = append(tuiSkip, journey.Name)
		}
	}
	orNone := func(items []string) string {
		if len(items) == 0 {
			return "none"
		}
		return strings.Join(items, ", ")
	}
	tuiIDs := fmt.Sprintf("%s=%s; passed (%d): %s; failed (%d): %s; skipped (%d): %s",
		words.TUIJourney, tuiMain, len(tuiPass), orNone(tuiPass), len(tuiFail), orNone(tuiFail), len(tuiSkip), orNone(tuiSkip))
	tuiStatus := "BLOCKED"
	if tuiMain == "FAIL" || len(tuiFail) > 0 {
		tuiStatus = "FAIL"
	} else if tuiMain == "PASS" && len(tuiPass) > 0 {
		tuiStatus = "PASS"
	}
	rows = append(rows, MacMatrixRow{words.TUICell, tuiStatus, tuiIDs})
	var unsupported []string
	for _, row := range words.Unsupported {
		rows = append(rows, MacMatrixRow{row.Cell, "UNSUPPORTED", row.Cases})
		unsupported = append(unsupported, row.Cell)
	}

	var cells []CaseStatus
	for _, row := range rows {
		cells = append(cells, CaseStatus{row.Cell, row.Result})
	}
	cellTally := tally(cells)
	var smokeTallyItems []CaseStatus
	for _, key := range smokeKeys {
		smokeTallyItems = append(smokeTallyItems, CaseStatus{key, smoke[key].Result})
	}
	smokeTally := tally(smokeTallyItems)
	var journeyTallyItems []CaseStatus
	for _, journey := range in.Journeys {
		result := journey.Outcome
		if result == "SKIP" {
			result = "BLOCKED"
		}
		journeyTallyItems = append(journeyTallyItems, CaseStatus{journey.Name, result})
	}
	journeyTally := tally(journeyTallyItems)
	invGate := smoke[words.GateCase]

	var problems []string
	if len(failedSteps) > 0 {
		problems = append(problems, "steps that could not run: "+strings.Join(failedSteps, " | "))
	}
	for _, key := range smokeKeys {
		row := smoke[key]
		if row.Result == "FAIL" || row.Result == "BLOCKED" || row.Result == "NOT RUN" {
			problems = append(problems, strings.TrimSpace(fmt.Sprintf("%s: %s %s", key, row.Result, row.Issue)))
		}
	}
	var failedJourneys []string
	for _, journey := range in.Journeys {
		if journey.Outcome == "FAIL" {
			failedJourneys = append(failedJourneys, journey.Name)
		}
	}
	if len(failedJourneys) > 0 {
		problems = append(problems, fmt.Sprintf("%d journeys failed: %s", len(failedJourneys), strings.Join(failedJourneys, ", ")))
	}
	if in.TrustNote != "" {
		problems = append(problems, words.TrustPrefix+in.TrustNote)
	}
	if in.SweepKnown && in.SweepFail != 0 {
		problems = append(problems, fmt.Sprintf("%s: %d failures", words.SweepJourney, in.SweepFail))
	}
	if in.Leaks != 0 {
		problems = append(problems, fmt.Sprintf("secret scan matched %d times", in.Leaks))
	}
	problems = append(problems, words.StandingProblems...)
	notAllPass := false
	for _, key := range smokeKeys {
		if smoke[key].Result != "PASS" {
			notAllPass = true
		}
	}
	verdict := "No failure measured. "
	if len(failedSteps) > 0 || len(failedJourneys) > 0 || (in.SweepKnown && in.SweepFail != 0) || in.Leaks != 0 || notAllPass {
		verdict = "NOT QUALIFIED. "
	}
	verdict += strings.Join(problems, "; ")

	skippedJourneys := 0
	for _, journey := range in.Journeys {
		if journey.Outcome == "SKIP" {
			skippedJourneys++
		}
	}
	var blockedSmoke []string
	for _, key := range smokeKeys {
		row := smoke[key]
		if row.Result == "BLOCKED" || row.Result == "NOT RUN" {
			text := row.Issue
			if text == "" {
				text = row.Result
			}
			blockedSmoke = append(blockedSmoke, key+": "+text)
		}
	}
	blockedText := fmt.Sprintf("smoke %d", smokeTally["BLOCKED"]+smokeTally["NOT RUN"])
	if smokeTally["BLOCKED"]+smokeTally["NOT RUN"] > 0 {
		blockedText += " (" + strings.Join(blockedSmoke, ", ") + ")"
	}
	failText := fmt.Sprintf("smoke %d; journeys %d", smokeTally["FAIL"], len(failedJourneys))
	if len(failedJourneys) > 0 {
		failText += " (" + strings.Join(failedJourneys, ", ") + ")"
	}
	failText += fmt.Sprintf("; matrix cells %d", cellTally["FAIL"])
	summary := in.Summary
	if summary == "" {
		summary = "summary line missing"
	}
	versionText := in.Version
	if versionText == "" {
		versionText = "not measured"
	}
	opsText := "not measured"
	if in.OpsKnown {
		opsText = strconv.Itoa(in.OpsTotal)
	}
	cliText := "not measured"
	if in.CliKnown {
		cliText = fmt.Sprintf("%d/%d --help checked, %d/%d run for real (top-level plus subcommands as printed by the %s journey; "+
			"counted by %s, not by the inventory gate)", in.CliHelped, in.CliTotal, in.CliExercise, in.CliTotal, words.SweepJourney, words.Counter)
	}
	issue := invGate.Issue
	if issue == "" {
		issue = "no issue text"
	}
	record := [][2]string{
		{"Run ID", in.RunID},
		{"Tier", words.Tier},
		{"Build SHA/digest", fmt.Sprintf("%s / sha256:%s (engine version %s, %s)", in.BuildSHA, in.Digest, versionText, in.Engine)},
		{"Started/finished", fmt.Sprintf("%s / %s", in.Started.Format("2006-01-02T15:04:05.000000-07:00"), in.Finished.Format("2006-01-02T15:04:05.000000-07:00"))},
		{"Hosts", fmt.Sprintf("%s; %s; SHELL=%s; TERM_PROGRAM=%s", in.SwLine, in.Arch, in.Shell, in.TermProgram)},
		{"Inventory digests", fmt.Sprintf(words.InventoryReport, invGate.Result, issue)},
		{"Required cases", fmt.Sprintf("smoke %d (%s); journeys %d (%s); matrix cells %d", len(words.SmokeCases), strings.Join(words.SmokeCases, ", "), len(in.Journeys), summary, len(rows))},
		{"PASS", fmt.Sprintf("smoke %d; journeys %d; matrix cells %d", smokeTally["PASS"], journeyTally["PASS"], cellTally["PASS"])},
		{"FAIL", failText},
		{"BLOCKED", fmt.Sprintf("%s; journeys skipped %d (a skip is not a pass); matrix cells %d", blockedText, skippedJourneys, cellTally["BLOCKED"])},
		{"UNSUPPORTED", fmt.Sprintf("matrix cells %d (%s)", cellTally["UNSUPPORTED"], strings.Join(unsupported, ", "))},
		{"OpenAPI operations covered/total", fmt.Sprintf("not measured/%s (counted by %s from GET %s operationIds, not by the inventory gate)", opsText, words.Counter, product.ContractPath)},
		{"CLI leaf commands covered/total", cliText},
		{"Slash entries+aliases+effects covered/total", "not measured"},
		{"Canon atoms covered/total", "not measured"},
		{"Process reconciliation before/after", fmt.Sprintf("before %d processes, after %d; diff: %s; data folder diff: %s",
			len(in.Before), len(in.After), DiffLines(in.Before, in.After), in.DataDiff)},
		{"Secret scan", fmt.Sprintf("%d matches (%s)", in.Leaks, in.LeakDetail)},
		{"Artifact directory", in.Out},
		{"Issue links", words.Issues},
		{"Verdict", verdict},
	}
	return MacRecord{Rows: rows, Record: record, Verdict: verdict}
}

func WriteMacRecord(out string, record MacRecord) error {
	var matrix strings.Builder
	matrix.WriteString("Cell\tResult\tCases\n")
	for _, row := range record.Rows {
		fmt.Fprintf(&matrix, "%s\t%s\t%s\n", row.Cell, row.Result, row.Cases)
	}
	if err := os.WriteFile(filepath.Join(out, "macos-matrix.tsv"), []byte(matrix.String()), 0o644); err != nil {
		return err
	}
	var text strings.Builder
	for _, pair := range record.Record {
		fmt.Fprintf(&text, "%s: %s\n", pair[0], pair[1])
	}
	return os.WriteFile(filepath.Join(out, "run-record.txt"), []byte(text.String()), 0o644)
}

type GoTestEvent struct {
	Action  string  `json:"Action"`
	Package string  `json:"Package"`
	Test    string  `json:"Test"`
	Elapsed float64 `json:"Elapsed"`
	Output  string  `json:"Output"`
}

type GoTestOutcome struct {
	Package string
	Test    string
	Outcome string
	Elapsed float64
	Message string
}

var goLogLine = regexp.MustCompile(`^\s+\S+\.go:\d+: (.*)$`)

func ParseGoTestJSON(raw string) ([]GoTestOutcome, []string, []string) {
	outputs := map[string][]string{}
	var outcomes []GoTestOutcome
	failedPackages := map[string]bool{}
	failingTests := map[string]bool{}
	packageOutput := map[string]bool{}
	scanner := bufio.NewScanner(strings.NewReader(raw))
	scanner.Buffer(make([]byte, 1<<20), 64<<20)
	for scanner.Scan() {
		var event GoTestEvent
		if json.Unmarshal(scanner.Bytes(), &event) != nil {
			continue
		}
		key := event.Package + "\x00" + event.Test
		switch event.Action {
		case "output":
			if event.Test != "" {
				outputs[key] = append(outputs[key], strings.TrimRight(event.Output, "\n"))
			}
		case "pass", "fail", "skip":
			if event.Test == "" {
				if event.Action == "fail" {
					failedPackages[event.Package] = true
				}
				continue
			}
			if strings.Contains(event.Test, "/") {
				if event.Action == "fail" {
					failingTests[event.Package+"\x00"+strings.SplitN(event.Test, "/", 2)[0]] = true
				}
				continue
			}
			message := ""
			for _, line := range outputs[key] {
				if match := goLogLine.FindStringSubmatch(line); match != nil {
					message = match[1]
					if event.Action != "pass" {
						break
					}
				}
			}
			outcomes = append(outcomes, GoTestOutcome{Package: event.Package, Test: event.Test, Outcome: strings.ToUpper(event.Action), Elapsed: event.Elapsed, Message: message})
			packageOutput[event.Package] = true
		}
	}
	var buildFailures []string
	for pkg := range failedPackages {
		hasFailingTest := false
		for _, outcome := range outcomes {
			if outcome.Package == pkg && outcome.Outcome == "FAIL" {
				hasFailingTest = true
			}
		}
		if !hasFailingTest {
			buildFailures = append(buildFailures, pkg)
		}
	}
	sort.Strings(buildFailures)
	var sweepOutput []string
	for key, lines := range outputs {
		if strings.Contains(key, "\x00") {
			sweepOutput = append(sweepOutput, lines...)
		}
	}
	return outcomes, buildFailures, sweepOutput
}

func SnakeOf(goTest string) string {
	name := strings.TrimPrefix(goTest, "Test")
	var out []rune
	runes := []rune(name)
	for i, r := range runes {
		upper := r >= 'A' && r <= 'Z'
		if upper && i > 0 {
			previous := runes[i-1]
			nextLower := i+1 < len(runes) && runes[i+1] >= 'a' && runes[i+1] <= 'z'
			if (previous >= 'a' && previous <= 'z') || (previous >= '0' && previous <= '9') || nextLower {
				out = append(out, '_')
			}
		}
		out = append(out, []rune(strings.ToLower(string(r)))...)
	}
	return string(out)
}

func JourneyNames(inventoryPath string) map[string]string {
	names := map[string]string{}
	file, err := os.Open(inventoryPath)
	if err != nil {
		return names
	}
	defer file.Close()
	scanner := bufio.NewScanner(file)
	scanner.Buffer(make([]byte, 1<<20), 16<<20)
	for scanner.Scan() {
		var row struct {
			Name   string `json:"name"`
			GoTest string `json:"go_test"`
			GoPkg  string `json:"go_package"`
		}
		if json.Unmarshal(scanner.Bytes(), &row) == nil && row.GoTest != "" {
			names[row.GoPkg+"::"+row.GoTest] = row.Name
		}
	}
	return names
}

func containsAnyOf(text string, parts []string) bool {
	for _, part := range parts {
		if strings.Contains(text, part) {
			return true
		}
	}
	return false
}

func hasAnyPrefix(text string, prefixes []string) bool {
	for _, prefix := range prefixes {
		if strings.HasPrefix(text, prefix) {
			return true
		}
	}
	return false
}
