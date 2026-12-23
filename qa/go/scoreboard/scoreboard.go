package scoreboard

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/taskset"
)

const (
	bootstrapRounds = 2000
	AttemptTimeout  = 900 * time.Second
	z95             = 1.959963984540054
)

// Product is what a consumer declares once, through Configure, before any call.
type Product struct {
	// Benchmark names the run in the manifest and the table title.
	Benchmark string
	Arms      []string
	Factors   []string
	// Paths are slash separated and relative to the repository root.
	PerformanceFile string
	EvidenceDir     string
	// ReadsName titles the baseline table in PerformanceFile and ReadsKey is
	// its manifest key. A cell holding Placeholder counts as unavailable.
	ReadsName   string
	ReadsKey    string
	Placeholder string

	BootstrapSeed uint32
	TempPrefix    string
}

var product Product

// Configure declares the consuming product.
func Configure(value Product) {
	product = value
}

type Arm struct {
	Argv        []string
	CostRegex   string
	FailedRegex string
	Env         []string
}

type Ablation struct {
	Arm string
	Off []string
	On  []string
}

type Config struct {
	Model     string
	Arms      map[string]Arm
	Ablations map[string]Ablation
}

type Variant struct {
	Name  string
	Arms  []string
	Extra []string
}

type Record struct {
	Arm             string   `json:"arm"`
	Variant         string   `json:"variant"`
	Task            string   `json:"task"`
	Repeat          int      `json:"repeat"`
	Model           string   `json:"model"`
	RC              *int     `json:"rc"`
	LaunchError     string   `json:"launch_error,omitempty"`
	Seconds         float64  `json:"seconds"`
	CostUSD         *float64 `json:"cost_usd"`
	FailedToolCalls *float64 `json:"failed_tool_calls"`
	Passed          bool     `json:"passed"`
	VerifierTail    string   `json:"verifier_tail,omitempty"`
}

type Env struct {
	RepoRoot string
	Stdout   io.Writer
	Stderr   io.Writer
	Prepare  func(*exec.Cmd)
	Now      func() time.Time
}

func (e Env) performance() string {
	return filepath.Join(e.RepoRoot, filepath.FromSlash(product.PerformanceFile))
}

func (e Env) evidence() string {
	return filepath.Join(e.RepoRoot, filepath.FromSlash(product.EvidenceDir))
}

func ReadBaselineReads(performance string) map[string]string {
	data, err := os.ReadFile(performance)
	if err != nil {
		return map[string]string{filepath.Base(performance): "unavailable (file not found)"}
	}
	separator := regexp.MustCompile(`^\|\s*-`)
	reads := map[string]string{}
	inside := false
	for _, line := range strings.Split(string(data), "\n") {
		line = strings.TrimRight(line, "\r")
		if strings.HasPrefix(line, "### ") {
			inside = strings.TrimSpace(line) == "### "+product.ReadsName+" reads"
			continue
		}
		if inside && strings.HasPrefix(line, "|") && !separator.MatchString(line) {
			var cells []string
			for _, cell := range strings.Split(strings.Trim(strings.TrimSpace(line), "|"), "|") {
				cells = append(cells, strings.TrimSpace(cell))
			}
			if len(cells) >= 2 && cells[0] != "Metric" {
				value := cells[1]
				if value == "" || strings.Contains(value, product.Placeholder) {
					value = "unavailable"
				}
				reads[cells[0]] = value
			}
		}
	}
	return reads
}

type exitError struct {
	message string
}

func (e exitError) Error() string { return e.message }

func stringList(value any) ([]string, bool) {
	list, ok := value.([]any)
	if !ok {
		return nil, false
	}
	out := make([]string, 0, len(list))
	for _, item := range list {
		text, ok := item.(string)
		if !ok {
			return nil, false
		}
		out = append(out, text)
	}
	return out, true
}

func LoadConfig(path string) (Config, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return Config{}, err
	}
	var raw map[string]any
	if err := json.Unmarshal(data, &raw); err != nil {
		return Config{}, err
	}
	model, _ := raw["model"].(string)
	if model == "" {
		return Config{}, exitError{"the arms config needs one non-empty model id"}
	}
	config := Config{Model: model, Arms: map[string]Arm{}, Ablations: map[string]Ablation{}}
	arms, _ := raw["arms"].(map[string]any)
	var unknown []string
	for name := range arms {
		if !contains(product.Arms, name) {
			unknown = append(unknown, name)
		}
	}
	sort.Strings(unknown)
	if len(unknown) > 0 {
		return Config{}, exitError{fmt.Sprintf("unknown arms in the config: %v; the named arms are %v", unknown, product.Arms)}
	}
	for _, name := range product.Arms {
		entry, present := arms[name]
		if !present {
			continue
		}
		fields, _ := entry.(map[string]any)
		argv, ok := stringList(fields["argv"])
		if !ok || len(argv) == 0 {
			return Config{}, exitError{fmt.Sprintf("arm %s: argv must be a non-empty list of strings", name)}
		}
		hasModel := false
		for _, part := range argv {
			if strings.Contains(part, "{model}") {
				hasModel = true
			}
		}
		if !hasModel {
			return Config{}, exitError{fmt.Sprintf("arm %s: argv must contain {model} so every arm runs the same model", name)}
		}
		arm := Arm{Argv: argv}
		arm.CostRegex, _ = fields["cost_regex"].(string)
		arm.FailedRegex, _ = fields["failed_regex"].(string)
		arm.Env, _ = stringList(fields["env"])
		config.Arms[name] = arm
	}
	ablations, _ := raw["ablations"].(map[string]any)
	var factors []string
	for factor := range ablations {
		factors = append(factors, factor)
	}
	sort.Strings(factors)
	for _, factor := range factors {
		if !contains(product.Factors, factor) {
			return Config{}, exitError{fmt.Sprintf("unknown ablation factor %q; the factors are %v", factor, product.Factors)}
		}
		fields, _ := ablations[factor].(map[string]any)
		armName, _ := fields["arm"].(string)
		if _, configured := config.Arms[armName]; !configured {
			return Config{}, exitError{fmt.Sprintf("ablation %s: its arm %q is not configured", factor, armName)}
		}
		off, _ := stringList(fields["off"])
		on, _ := stringList(fields["on"])
		config.Ablations[factor] = Ablation{Arm: armName, Off: off, On: on}
	}
	return config, nil
}

func contains(list []string, item string) bool {
	for _, candidate := range list {
		if candidate == item {
			return true
		}
	}
	return false
}

func (c Config) Variants(ablate, state string) ([]Variant, error) {
	var configured []string
	for _, name := range product.Arms {
		if _, ok := c.Arms[name]; ok {
			configured = append(configured, name)
		}
	}
	out := []Variant{{Name: "baseline", Arms: configured}}
	if ablate != "" {
		spec, ok := c.Ablations[ablate]
		if !ok {
			return nil, exitError{fmt.Sprintf("no argv is configured for the ablation %q", ablate)}
		}
		extra := spec.Off
		if state == "on" {
			extra = spec.On
		}
		out = append(out, Variant{Name: ablate + "=" + state, Arms: []string{spec.Arm}, Extra: append([]string{}, extra...)})
	}
	return out, nil
}

type Options struct {
	ArmsPath      string
	Tasks         []string
	Langs         []string
	Repeat        int
	Ablate        string
	AblationState string
	Jobs          int
	SpendApproved bool
	SpendLimit    *float64
	Out           string
}

func (c Config) Manifest(set taskset.Set, ids []string, plan int, opts Options, performance string) (map[string]any, error) {
	arms := map[string]any{}
	for name, arm := range c.Arms {
		envNames := arm.Env
		if envNames == nil {
			envNames = []string{}
		}
		arms[name] = map[string]any{"program": filepath.Base(arm.Argv[0]), "argv_parts": len(arm.Argv),
			"cost_regex_set": arm.CostRegex != "", "failed_regex_set": arm.FailedRegex != "", "env_names": envNames}
	}
	var notConfigured []string
	for _, name := range product.Arms {
		if _, ok := c.Arms[name]; !ok {
			notConfigured = append(notConfigured, name)
		}
	}
	variants, err := c.Variants(opts.Ablate, opts.AblationState)
	if err != nil {
		return nil, err
	}
	var variantNames []string
	for _, variant := range variants {
		variantNames = append(variantNames, variant.Name)
	}
	var tasks []any
	for _, id := range ids {
		lang, err := set.Lang(id)
		if err != nil {
			return nil, err
		}
		tasks = append(tasks, map[string]any{"id": id, "lang": lang})
	}
	var limit any
	if opts.SpendLimit != nil {
		limit = *opts.SpendLimit
	}
	if notConfigured == nil {
		notConfigured = []string{}
	}
	if tasks == nil {
		tasks = []any{}
	}
	return map[string]any{
		"schema": 1, "ben": product.Benchmark, "model": c.Model, "arms": arms, "not_configured": notConfigured,
		"variants": variantNames, "tasks": tasks, "repeat": opts.Repeat, "planned_attempts": plan,
		"spend":          map[string]any{"approved": opts.SpendApproved, "limit_usd": limit},
		product.ReadsKey: ReadBaselineReads(performance),
	}, nil
}

func ReadGroup(pattern, text string) *float64 {
	if pattern == "" {
		return nil
	}
	compiled, err := regexp.Compile(pattern)
	if err != nil {
		return nil
	}
	found := compiled.FindAllStringSubmatch(text, -1)
	if len(found) == 0 {
		return nil
	}
	last := found[len(found)-1]
	var chosen string
	switch {
	case compiled.NumSubexp() == 0:
		chosen = last[0]
	case compiled.NumSubexp() == 1:
		chosen = last[1]
	default:
		return nil
	}
	value, err := strconv.ParseFloat(strings.TrimSpace(chosen), 64)
	if err != nil {
		return nil
	}
	return &value
}

func replacePlaceholders(part, model, prompt, workspace string) string {
	return strings.NewReplacer("{model}", model, "{prompt}", prompt, "{workspace}", workspace).Replace(part)
}

func (e Env) RunAttempt(config Config, set taskset.Set, arm, variant string, extra []string, task string, repeat int) Record {
	armConfig := config.Arms[arm]
	prompt, _ := set.Prompt(task)
	record := Record{Arm: arm, Variant: variant, Task: task, Repeat: repeat, Model: config.Model}
	root, err := os.MkdirTemp("", product.TempPrefix)
	if err != nil {
		record.LaunchError = err.Error()
		return record
	}
	defer os.RemoveAll(root)
	os.Chmod(root, 0o755)
	workspace, home := filepath.Join(root, "workspace"), filepath.Join(root, "home")
	os.MkdirAll(home, 0o755)
	taskset.CopyTree(filepath.Join(set.Task(task), "repo"), workspace)
	os.MkdirAll(workspace, 0o755)
	var argv []string
	for _, part := range append(append([]string{}, armConfig.Argv...), extra...) {
		argv = append(argv, replacePlaceholders(part, config.Model, prompt, workspace))
	}
	lang := os.Getenv("LANG")
	if lang == "" {
		lang = "C.UTF-8"
	}
	environment := []string{"PATH=" + os.Getenv("PATH"), "HOME=" + home, "LANG=" + lang}
	for _, name := range armConfig.Env {
		if value, present := os.LookupEnv(name); present {
			environment = append(environment, name+"="+value)
		}
	}
	started := time.Now()
	var stdout bytes.Buffer
	deadline, cancel := context.WithTimeout(context.Background(), AttemptTimeout)
	cmd := exec.CommandContext(deadline, argv[0], argv[1:]...)
	cmd.Dir = workspace
	cmd.Env = environment
	cmd.Stdout = &stdout
	if e.Prepare != nil {
		e.Prepare(cmd)
	}
	runErr := cmd.Run()
	timedOut := deadline.Err() != nil
	cancel()
	switch {
	case timedOut:
		record.LaunchError = fmt.Sprintf("arm timed out after %d s", int(AttemptTimeout.Seconds()))
	case runErr == nil:
		code := 0
		record.RC = &code
	default:
		if exit, ok := runErr.(*exec.ExitError); ok {
			code := exit.ExitCode()
			record.RC = &code
		} else {
			message := runErr.Error()
			if len(message) > 200 {
				message = message[:200]
			}
			record.LaunchError = message
		}
	}
	record.Seconds = math.Round(time.Since(started).Seconds()*10) / 10
	record.CostUSD = ReadGroup(armConfig.CostRegex, stdout.String())
	record.FailedToolCalls = ReadGroup(armConfig.FailedRegex, stdout.String())
	passed, tail := set.RunHidden(task, workspace, taskset.HiddenOptions{Prepare: e.Prepare})
	record.Passed = passed
	if !passed {
		if len(tail) > 300 {
			tail = tail[len(tail)-300:]
		}
		record.VerifierTail = tail
	}
	return record
}

func Wilson(k, n int) (float64, float64, float64, bool) {
	if n == 0 {
		return 0, 0, 0, false
	}
	p := float64(k) / float64(n)
	nf := float64(n)
	denominator := 1 + z95*z95/nf
	centre := (p + z95*z95/(2*nf)) / denominator
	half := z95 * math.Sqrt(p*(1-p)/nf+z95*z95/(4*nf*nf)) / denominator
	return p, math.Max(0, centre-half), math.Min(1, centre+half), true
}

type costPass struct {
	cost   float64
	passed int
}

func BootstrapCostPerPass(pairs []costPass) (float64, float64, bool) {
	rng := newMersenne(product.BootstrapSeed)
	n := len(pairs)
	var samples []float64
	for round := 0; round < bootstrapRounds; round++ {
		costSum, passSum := 0.0, 0
		for i := 0; i < n; i++ {
			pair := pairs[rng.randrange(n)]
			costSum += pair.cost
			passSum += pair.passed
		}
		if passSum > 0 {
			samples = append(samples, costSum/float64(passSum))
		}
	}
	if len(samples) == 0 {
		return 0, 0, false
	}
	sort.Float64s(samples)
	high := int(0.975 * float64(len(samples)))
	if high > len(samples)-1 {
		high = len(samples) - 1
	}
	return samples[int(0.025*float64(len(samples)))], samples[high], true
}

type Summary struct {
	Attempts            int
	VerifiedPasses      int
	PassRate            float64
	PassRateKnown       bool
	PassRateLow         float64
	PassRateHigh        float64
	TotalCostKnown      bool
	TotalCost           float64
	CostPerVerifiedPass float64
	CostPerPassKnown    bool
	CostPerPassLow      float64
	CostPerPassHigh     float64
	CostPerPassCIKnown  bool
	FailedToolCalls     float64
}

func Summarize(records []Record, arm, variant string) Summary {
	var rows []Record
	for _, record := range records {
		if record.Arm == arm && record.Variant == variant {
			rows = append(rows, record)
		}
	}
	summary := Summary{Attempts: len(rows)}
	costKnown := len(rows) > 0
	for _, row := range rows {
		if row.Passed {
			summary.VerifiedPasses++
		}
		if row.CostUSD == nil {
			costKnown = false
		} else {
			summary.TotalCost += *row.CostUSD
		}
		if row.FailedToolCalls != nil {
			summary.FailedToolCalls += *row.FailedToolCalls
		}
	}
	summary.PassRate, summary.PassRateLow, summary.PassRateHigh, summary.PassRateKnown = Wilson(summary.VerifiedPasses, summary.Attempts)
	summary.TotalCostKnown = costKnown
	if costKnown && summary.VerifiedPasses > 0 {
		summary.CostPerVerifiedPass = summary.TotalCost / float64(summary.VerifiedPasses)
		summary.CostPerPassKnown = true
		var pairs []costPass
		for _, row := range rows {
			passed := 0
			if row.Passed {
				passed = 1
			}
			pairs = append(pairs, costPass{cost: *row.CostUSD, passed: passed})
		}
		summary.CostPerPassLow, summary.CostPerPassHigh, summary.CostPerPassCIKnown = BootstrapCostPerPass(pairs)
	}
	return summary
}

func pyNumber(value float64) string {
	if value == math.Trunc(value) && math.Abs(value) < 1e16 {
		return strconv.FormatFloat(value, 'f', 1, 64)
	}
	return strconv.FormatFloat(value, 'g', -1, 64)
}

func WriteScoreboard(outName string, manifest map[string]any, records []Record, spent float64) string {
	spend, _ := manifest["spend"].(map[string]any)
	limit := "None"
	if value, ok := spend["limit_usd"].(float64); ok {
		limit = pyNumber(value)
	}
	notConfigured, _ := manifest["not_configured"].([]string)
	notConfiguredText := strings.Join(notConfigured, ", ")
	if notConfiguredText == "" {
		notConfiguredText = "none"
	}
	lines := []string{fmt.Sprintf("# %s scoreboard, model %v", product.Benchmark, manifest["model"]), "",
		fmt.Sprintf("Run: %s. Attempts recorded: %d. Spend recorded: $%.2f against a limit of $%s. Repeat per task: %v.",
			outName, len(records), spent, limit, manifest["repeat"]),
		"", fmt.Sprintf("Arms not configured and not run: %s.", notConfiguredText), "",
		"| Arm | Variant | Attempts | Verified passes | Pass rate (95% Wilson) | Cost per verified pass (95% bootstrap) | Failed tool calls |",
		"|---|---|---|---|---|---|---|"}
	variants, _ := manifest["variants"].([]string)
	armsInManifest, _ := manifest["arms"].(map[string]any)
	for _, variant := range variants {
		for _, arm := range product.Arms {
			if _, configured := armsInManifest[arm]; !configured {
				continue
			}
			seen := false
			for _, record := range records {
				if record.Arm == arm && record.Variant == variant {
					seen = true
				}
			}
			if !seen {
				continue
			}
			summary := Summarize(records, arm, variant)
			rate := "n/a"
			if summary.PassRateKnown {
				rate = fmt.Sprintf("%.1f%% (%.1f to %.1f)", 100*summary.PassRate, 100*summary.PassRateLow, 100*summary.PassRateHigh)
			}
			var cost string
			switch {
			case !summary.TotalCostKnown && summary.Attempts > 0:
				cost = "cost unavailable"
			case !summary.CostPerPassKnown:
				cost = "no verified pass"
			case summary.CostPerPassCIKnown:
				cost = fmt.Sprintf("$%.3f ($%.3f to $%.3f)", summary.CostPerVerifiedPass, summary.CostPerPassLow, summary.CostPerPassHigh)
			default:
				cost = fmt.Sprintf("$%.3f", summary.CostPerVerifiedPass)
			}
			lines = append(lines, fmt.Sprintf("| %s | %s | %d | %d | %s | %s | %s |", arm, variant, summary.Attempts,
				summary.VerifiedPasses, rate, cost, strconv.FormatFloat(summary.FailedToolCalls, 'f', -1, 64)))
		}
	}
	lines = append(lines, "", "Cost per verified pass counts every attempt, failed attempts included, in the numerator. "+
		"A target is not a result; this table is the only basis for a claim of best.", "",
		"## "+product.ReadsName+" reads (from "+product.PerformanceFile+")", "")
	reads, _ := manifest[product.ReadsKey].(map[string]string)
	var names []string
	for name := range reads {
		names = append(names, name)
	}
	sort.Strings(names)
	for _, name := range names {
		lines = append(lines, fmt.Sprintf("- %s: %s", name, reads[name]))
	}
	return strings.Join(lines, "\n") + "\n"
}

type job struct {
	arm, variant string
	extra        []string
	task         string
	repeat       int
}

func (e Env) printf(format string, args ...any) {
	fmt.Fprintf(e.Stdout, format, args...)
}

func Main(env Env, args []string) int {
	if env.Stdout == nil {
		env.Stdout = io.Discard
	}
	if env.Stderr == nil {
		env.Stderr = io.Discard
	}
	if env.Now == nil {
		env.Now = time.Now
	}
	opts, usage := parseArgs(args)
	if usage != "" {
		fmt.Fprintf(env.Stderr, "scoreboard: error: %s\n", usage)
		return 2
	}
	set := taskset.Open(env.RepoRoot)
	config, err := LoadConfig(opts.ArmsPath)
	if err != nil {
		fmt.Fprintln(env.Stderr, err)
		return 1
	}
	ids, err := set.IDs(opts.Tasks, opts.Langs)
	if err != nil {
		fmt.Fprintln(env.Stderr, err)
		return 1
	}
	variants, err := config.Variants(opts.Ablate, opts.AblationState)
	if err != nil {
		fmt.Fprintln(env.Stderr, err)
		return 1
	}
	var plan []job
	for _, variant := range variants {
		for _, arm := range variant.Arms {
			for _, task := range ids {
				for repeat := 1; repeat <= opts.Repeat; repeat++ {
					plan = append(plan, job{arm, variant.Name, variant.Extra, task, repeat})
				}
			}
		}
	}
	manifest, err := config.Manifest(set, ids, len(plan), opts, env.performance())
	if err != nil {
		fmt.Fprintln(env.Stderr, err)
		return 1
	}
	limitGiven := opts.SpendLimit != nil
	if !(opts.SpendApproved && limitGiven) {
		env.printf("%s scoreboard: run manifest. Spend is OFF unless --spend-approved and --spend-limit-usd are both given.\n", product.Benchmark)
		env.printf("%s\n", taskset.JSONIndent(manifest))
		env.printf("spend: OFF. No arm was started and no provider was called.\n")
		if opts.SpendApproved || limitGiven {
			env.printf("refused: --spend-approved and --spend-limit-usd must be given together; no arm was started.\n")
			return 2
		}
		return 0
	}
	limit := *opts.SpendLimit
	if limit <= 0 {
		env.printf("refused: --spend-limit-usd must be above zero.\n")
		return 2
	}
	var uncosted []string
	for _, name := range product.Arms {
		if arm, ok := config.Arms[name]; ok && arm.CostRegex == "" {
			uncosted = append(uncosted, name)
		}
	}
	if len(uncosted) > 0 {
		env.printf("refused: arms %v have no cost_regex, so the spend limit cannot be enforced; no arm was started.\n", uncosted)
		return 2
	}
	if len(plan) == 0 {
		env.printf("refused: no arm is configured for this run.\n")
		return 2
	}
	runID := env.Now().UTC().Format("20060102T150405Z")
	out := opts.Out
	if out == "" {
		out = filepath.Join(env.evidence(), runID)
	}
	if err := os.MkdirAll(out, 0o755); err != nil {
		fmt.Fprintln(env.Stderr, err)
		return 1
	}
	os.WriteFile(filepath.Join(out, "manifest.json"), []byte(taskset.JSONIndent(manifest)), 0o644)
	attemptsPath := filepath.Join(out, "attempts.jsonl")
	os.WriteFile(attemptsPath, nil, 0o644)
	var (
		lock    sync.Mutex
		spent   float64
		records []Record
	)
	one := func(item job) {
		lock.Lock()
		if spent >= limit {
			lock.Unlock()
			return
		}
		lock.Unlock()
		record := env.RunAttempt(config, set, item.arm, item.variant, item.extra, item.task, item.repeat)
		lock.Lock()
		defer lock.Unlock()
		cost := "None"
		if record.CostUSD != nil {
			spent += *record.CostUSD
			cost = pyNumber(*record.CostUSD)
		}
		records = append(records, record)
		encoded, _ := json.Marshal(record)
		handle, err := os.OpenFile(attemptsPath, os.O_APPEND|os.O_WRONLY|os.O_CREATE, 0o644)
		if err == nil {
			handle.Write(append(encoded, '\n'))
			handle.Close()
		}
		verdict := "FAIL"
		if record.Passed {
			verdict = "PASS"
		}
		env.printf("%s %-12s %-22s %-30s rep %-3d cost %s spent $%.2f\n", verdict, item.arm, item.variant, item.task, item.repeat, cost, spent)
	}
	jobs := make(chan job)
	var group sync.WaitGroup
	for worker := 0; worker < opts.Jobs; worker++ {
		group.Add(1)
		go func() {
			defer group.Done()
			for item := range jobs {
				one(item)
			}
		}()
	}
	for _, item := range plan {
		jobs <- item
	}
	close(jobs)
	group.Wait()
	table := WriteScoreboard(filepath.Base(out), manifest, records, spent)
	os.WriteFile(filepath.Join(out, "SCOREBOARD.md"), []byte(table), 0o644)
	env.printf("evidence: %s\n", out)
	env.printf("spent about $%.2f of $%.2f; %d of %d attempts ran\n", spent, limit, len(records), len(plan))
	return 0
}

func parseArgs(args []string) (Options, string) {
	opts := Options{Langs: []string{"python"}, Repeat: 1, AblationState: "off", Jobs: 1}
	multi := map[string]bool{"--tasks": true, "--lang": true}
	single := map[string]bool{"--arms": true, "--repeat": true, "--ablate": true, "--ablation-state": true, "--jobs": true,
		"--spend-limit-usd": true, "--out": true}
	for i := 0; i < len(args); i++ {
		arg := args[i]
		name, inline, hasInline := strings.Cut(arg, "=")
		switch {
		case arg == "--spend-approved":
			opts.SpendApproved = true
		case multi[name]:
			var values []string
			if hasInline {
				values = append(values, inline)
			}
			for i+1 < len(args) && !strings.HasPrefix(args[i+1], "--") {
				i++
				values = append(values, args[i])
			}
			if name == "--tasks" {
				opts.Tasks = values
			} else {
				for _, lang := range values {
					if !contains(taskset.Langs, lang) {
						return opts, fmt.Sprintf("argument --lang: invalid choice: '%s' (choose from %v)", lang, taskset.Langs)
					}
				}
				if len(values) > 0 {
					opts.Langs = values
				}
			}
		case single[name]:
			value := inline
			if !hasInline {
				if i+1 >= len(args) {
					return opts, fmt.Sprintf("argument %s: expected one argument", name)
				}
				i++
				value = args[i]
			}
			switch name {
			case "--arms":
				opts.ArmsPath = value
			case "--out":
				opts.Out = value
			case "--ablate":
				if !contains(product.Factors, value) {
					return opts, fmt.Sprintf("argument --ablate: invalid choice: '%s' (choose from %v)", value, product.Factors)
				}
				opts.Ablate = value
			case "--ablation-state":
				if value != "off" && value != "on" {
					return opts, fmt.Sprintf("argument --ablation-state: invalid choice: '%s' (choose from 'off', 'on')", value)
				}
				opts.AblationState = value
			case "--repeat", "--jobs":
				number, err := strconv.Atoi(value)
				if err != nil {
					return opts, fmt.Sprintf("argument %s: invalid int value: '%s'", name, value)
				}
				if name == "--repeat" {
					opts.Repeat = number
				} else {
					opts.Jobs = number
				}
			case "--spend-limit-usd":
				number, err := strconv.ParseFloat(value, 64)
				if err != nil {
					return opts, fmt.Sprintf("argument --spend-limit-usd: invalid float value: '%s'", value)
				}
				opts.SpendLimit = &number
			}
		default:
			return opts, fmt.Sprintf("unrecognized arguments: %s", arg)
		}
	}
	if opts.ArmsPath == "" {
		return opts, "the following arguments are required: --arms"
	}
	if opts.Repeat < 1 || opts.Jobs < 1 {
		return opts, "--repeat and --jobs must be at least 1"
	}
	return opts, ""
}
