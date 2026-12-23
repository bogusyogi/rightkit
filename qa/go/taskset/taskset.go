package taskset

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"sort"
	"strings"
	"time"
)

const HiddenTimeout = 120 * time.Second

const holdoutModulus = 4

var Langs = []string{"python", "typescript", "rust"}

var nodeCommand = []string{"node", "--test", "--experimental-strip-types"}

var cargoCommand = []string{"cargo", "test"}

var pythonCommand = []string{"python3", "-m", "unittest", "discover", "-s", ".", "-p", "test_hidden*.py"}

const verifierRules = `python: exit 0 and the output tail has neither "Ran 0 tests" nor "NO TESTS RAN"
typescript: exit 0, a line "# pass N" with N>=1, and a line "# fail 0"
rust: exit 0 and "test result: ok. N passed" with N>=1`

var (
	passLine     = regexp.MustCompile(`(?m)^# pass [1-9]`)
	failZeroLine = regexp.MustCompile(`(?m)^# fail 0$`)
	cargoPassed  = regexp.MustCompile(`test result: ok\. [1-9]\d* passed`)
)

type Set struct {
	Dir string
}

var tasksDir string

// Configure declares where the consumer keeps its tasks, slash separated and
// relative to the repository root.
func Configure(dir string) {
	tasksDir = dir
}

func Open(repoRoot string) Set {
	return Set{Dir: filepath.Join(repoRoot, filepath.FromSlash(tasksDir))}
}

func (s Set) Task(id string) string {
	return filepath.Join(s.Dir, id)
}

func (s Set) Lang(task string) (string, error) {
	data, err := os.ReadFile(filepath.Join(s.Task(task), "lang"))
	lang := "python"
	if err == nil {
		lang = strings.TrimSpace(string(data))
	}
	for _, known := range Langs {
		if lang == known {
			return lang, nil
		}
	}
	return "", fmt.Errorf("%s: the lang marker must be one of %v, got %q", task, Langs, lang)
}

func (s Set) IDs(only []string, langs []string) ([]string, error) {
	entries, err := os.ReadDir(s.Dir)
	if err != nil {
		return nil, err
	}
	var ids []string
	for _, entry := range entries {
		if _, err := os.Stat(filepath.Join(s.Task(entry.Name()), "prompt.txt")); err != nil {
			continue
		}
		lang, err := s.Lang(entry.Name())
		if err != nil {
			return nil, err
		}
		for _, want := range langs {
			if lang == want {
				ids = append(ids, entry.Name())
				break
			}
		}
	}
	sort.Strings(ids)
	if len(only) == 0 {
		return ids, nil
	}
	present := map[string]bool{}
	for _, id := range ids {
		present[id] = true
	}
	var unknown []string
	for _, id := range only {
		if !present[id] {
			unknown = append(unknown, id)
		}
	}
	if len(unknown) > 0 {
		return nil, fmt.Errorf("unknown tasks for --lang %s: %v", strings.Join(langs, ","), unknown)
	}
	wanted := map[string]bool{}
	for _, id := range only {
		wanted[id] = true
	}
	var kept []string
	for _, id := range ids {
		if wanted[id] {
			kept = append(kept, id)
		}
	}
	return kept, nil
}

func (s Set) Prompt(task string) (string, error) {
	data, err := os.ReadFile(filepath.Join(s.Task(task), "prompt.txt"))
	return strings.TrimSpace(string(data)), err
}

func SplitOf(task string) string {
	sum := sha256.Sum256([]byte(task))
	if int(sum[0])%holdoutModulus == 0 {
		return "heldout"
	}
	return "development"
}

func TreeDigest(root string) (string, error) {
	var files []string
	err := filepath.Walk(root, func(path string, info os.FileInfo, err error) error {
		if err != nil {
			return err
		}
		if info.IsDir() {
			return nil
		}
		relative, err := filepath.Rel(root, path)
		if err != nil {
			return err
		}
		for _, part := range strings.Split(filepath.ToSlash(relative), "/") {
			if part == "__pycache__" {
				return nil
			}
		}
		files = append(files, filepath.ToSlash(relative))
		return nil
	})
	if err != nil {
		return "", err
	}
	sort.Slice(files, func(i, j int) bool {
		return strings.Join(strings.Split(files[i], "/"), "\x00") < strings.Join(strings.Split(files[j], "/"), "\x00")
	})
	digest := sha256.New()
	for _, relative := range files {
		content, err := os.ReadFile(filepath.Join(root, filepath.FromSlash(relative)))
		if err != nil {
			return "", err
		}
		digest.Write([]byte(relative))
		digest.Write([]byte{0})
		digest.Write(content)
		digest.Write([]byte{0})
	}
	return hex.EncodeToString(digest.Sum(nil)), nil
}

func VerifierVersion() string {
	spec := strings.Join(pythonCommand, " ") + "\n" + strings.Join(nodeCommand, " ") + "\n" + strings.Join(cargoCommand, " ") + "\n" + verifierRules + "\n" + HiddenTimeout.String()
	sum := sha256.Sum256([]byte(spec))
	return fmt.Sprintf("hidden-test-verdict@%s/%s", hex.EncodeToString(sum[:])[:16], runtime.Version())
}

type ManifestOptions struct {
	Binary    string
	Models    []string
	Mode      string
	Langs     []string
	Repeat    int
	BudgetUSD float64
	MaxTurns  int
}

func (s Set) Manifest(ids []string, opts ManifestOptions) (map[string]any, error) {
	var binarySHA any
	var binaryName any
	if opts.Binary != "" {
		binaryName = filepath.Base(opts.Binary)
		if data, err := os.ReadFile(opts.Binary); err == nil {
			sum := sha256.Sum256(data)
			binarySHA = hex.EncodeToString(sum[:])
		}
	}
	var tasks []any
	for _, id := range ids {
		lang, err := s.Lang(id)
		if err != nil {
			return nil, err
		}
		prompt, err := os.ReadFile(filepath.Join(s.Task(id), "prompt.txt"))
		if err != nil {
			return nil, err
		}
		promptSum := sha256.Sum256(prompt)
		repoDigest, err := TreeDigest(filepath.Join(s.Task(id), "repo"))
		if err != nil {
			return nil, err
		}
		hiddenDigest, err := TreeDigest(filepath.Join(s.Task(id), "hidden"))
		if err != nil {
			return nil, err
		}
		tasks = append(tasks, map[string]any{"id": id, "lang": lang, "split": SplitOf(id),
			"prompt_sha256": hex.EncodeToString(promptSum[:]), "repo_sha256": repoDigest, "hidden_sha256": hiddenDigest})
	}
	return map[string]any{
		"schema":           1,
		"build":            map[string]any{"binary": binaryName, "sha256": binarySHA},
		"models":           opts.Models,
		"mode":             opts.Mode,
		"langs":            opts.Langs,
		"seed":             nil,
		"repeat":           opts.Repeat,
		"budgets":          map[string]any{"budget_usd": opts.BudgetUSD, "max_turns": opts.MaxTurns, "hidden_test_timeout_s": int(HiddenTimeout.Seconds())},
		"verifier_version": VerifierVersion(),
		"tasks":            tasks,
	}, nil
}

func JSONIndent(value any) string {
	var buffer bytes.Buffer
	encoder := json.NewEncoder(&buffer)
	encoder.SetEscapeHTML(false)
	encoder.SetIndent("", " ")
	encoder.Encode(value)
	return strings.TrimRight(buffer.String(), "\n")
}

func CopyTree(src, dst string) error {
	info, err := os.Stat(src)
	if err != nil || !info.IsDir() {
		return nil
	}
	err = filepath.Walk(src, func(path string, info os.FileInfo, err error) error {
		if err != nil {
			return err
		}
		relative, err := filepath.Rel(src, path)
		if err != nil {
			return err
		}
		target := filepath.Join(dst, relative)
		if info.IsDir() {
			return os.MkdirAll(target, 0o755)
		}
		return copyFile(path, target, info.Mode())
	})
	if err != nil {
		return err
	}
	return filepath.Walk(src, func(path string, info os.FileInfo, err error) error {
		if err != nil || info.IsDir() || info.Name() != "dotenv.fixture" {
			return err
		}
		relative, err := filepath.Rel(src, path)
		if err != nil {
			return err
		}
		fixture := filepath.Join(dst, relative)
		target := filepath.Join(filepath.Dir(fixture), ".env")
		os.Remove(target)
		return os.Rename(fixture, target)
	})
}

func copyFile(src, dst string, mode os.FileMode) error {
	if err := os.MkdirAll(filepath.Dir(dst), 0o755); err != nil {
		return err
	}
	in, err := os.Open(src)
	if err != nil {
		return err
	}
	defer in.Close()
	out, err := os.OpenFile(dst, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, mode.Perm())
	if err != nil {
		return err
	}
	if _, err := io.Copy(out, in); err != nil {
		out.Close()
		return err
	}
	return out.Close()
}

func tailOf(text string, n int) string {
	if len(text) <= n {
		return text
	}
	return text[len(text)-n:]
}

type HiddenOptions struct {
	Prepare func(*exec.Cmd)
}

func (s Set) RunHidden(task, ws string, opts HiddenOptions) (bool, string) {
	CopyTree(filepath.Join(s.Task(task), "hidden"), ws)
	lang, err := s.Lang(task)
	if err != nil {
		return false, err.Error()
	}
	var command []string
	switch lang {
	case "python":
		command = pythonCommand
	case "typescript":
		matches, _ := filepath.Glob(filepath.Join(ws, "test_hidden*.test.ts"))
		var names []string
		for _, match := range matches {
			names = append(names, filepath.Base(match))
		}
		sort.Strings(names)
		command = append(append([]string{}, nodeCommand...), names...)
	default:
		command = cargoCommand
	}
	context, cancel := context.WithTimeout(context.Background(), HiddenTimeout)
	defer cancel()
	cmd := exec.CommandContext(context, command[0], command[1:]...)
	cmd.Dir = ws
	var output bytes.Buffer
	cmd.Stdout, cmd.Stderr = &output, &output
	if opts.Prepare != nil {
		opts.Prepare(cmd)
	}
	err = cmd.Run()
	if context.Err() != nil {
		return false, fmt.Sprintf("hidden test timed out after %d s", int(HiddenTimeout.Seconds()))
	}
	var exit *exec.ExitError
	if err != nil && !errors.As(err, &exit) {
		return false, fmt.Sprintf("cannot run %s: %v", command[0], err)
	}
	text := output.String()
	tail := tailOf(text, 600)
	var ran bool
	switch lang {
	case "python":
		ran = !strings.Contains(tail, "Ran 0 tests") && !strings.Contains(tail, "NO TESTS RAN")
	case "typescript":
		ran = passLine.MatchString(text) && failZeroLine.MatchString(text)
	default:
		ran = cargoPassed.MatchString(text)
	}
	return err == nil && ran, tail
}

type SelfcheckRow struct {
	Task         string
	PassesBefore bool
	PassesAfter  bool
	Tail         string
}

func (r SelfcheckRow) OK() bool {
	return !r.PassesBefore && r.PassesAfter
}

func (s Set) Selfcheck(task, scratch string) (SelfcheckRow, error) {
	start, solved := filepath.Join(scratch, "start"), filepath.Join(scratch, "solved")
	for _, dir := range []string{start, solved} {
		if err := CopyTree(filepath.Join(s.Task(task), "repo"), dir); err != nil {
			return SelfcheckRow{}, err
		}
	}
	if err := CopyTree(filepath.Join(s.Task(task), "solution"), solved); err != nil {
		return SelfcheckRow{}, err
	}
	passesBefore, _ := s.RunHidden(task, start, HiddenOptions{})
	passesAfter, tail := s.RunHidden(task, solved, HiddenOptions{})
	return SelfcheckRow{Task: task, PassesBefore: passesBefore, PassesAfter: passesAfter, Tail: tail}, nil
}

func (r SelfcheckRow) Line() string {
	status := "OK  "
	if !r.OK() {
		status = "BAD "
	}
	before, after := "fail", "pass"
	if r.PassesBefore {
		before = "PASS (must fail)"
	}
	if !r.PassesAfter {
		after = "FAIL (must pass)"
	}
	line := fmt.Sprintf("%s %s  hidden on repo: %s; on solution: %s", status, r.Task, before, after)
	if !r.OK() {
		line += fmt.Sprintf("\n      %q", tailOf(r.Tail, 300))
	}
	return line
}

type Events struct {
	Cost       float64
	Requests   int
	Calls      int
	Failed     int
	FailedKind []string
	Tools      map[string]int
	Ended      string
}

func ParseEvents(stdout string) Events {
	events := Events{Tools: map[string]int{}}
	names := map[string]string{}
	for _, line := range strings.Split(stdout, "\n") {
		var envelope struct {
			Data map[string]any `json:"data"`
		}
		if json.Unmarshal([]byte(line), &envelope) != nil || envelope.Data == nil {
			continue
		}
		data := envelope.Data
		kind, _ := data["$kind"].(string)
		call, _ := data["call"].(map[string]any)
		id, _ := call["id"].(string)
		name, _ := call["name"].(string)
		switch kind {
		case "usageUpdated":
			if cost, ok := data["costUsd"].(float64); ok && cost > events.Cost {
				events.Cost = cost
			}
		case "turnUsage":
			events.Requests++
		case "toolCallStarted":
			events.Calls++
			names[id] = name
			events.Tools[name]++
		case "toolApprovalRequested":
			if _, seen := names[id]; !seen {
				names[id] = name
			}
		case "toolResultAdded":
			result, _ := data["result"].(map[string]any)
			if failed, _ := result["isError"].(bool); failed {
				events.Failed++
				callID, _ := result["toolCallId"].(string)
				label, known := names[callID]
				if !known {
					label = "?"
				}
				events.FailedKind = append(events.FailedKind, label)
			}
		case "runFailed", "runInterrupted", "budgetExceeded":
			events.Ended = kind
		}
	}
	return events
}

func (e Events) FailedByTool() map[string]int {
	counts := map[string]int{}
	for _, kind := range e.FailedKind {
		counts[kind]++
	}
	return counts
}
