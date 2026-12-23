package dogfood

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"sort"
	"strings"
	"time"
)

const (
	Unproven    = "unproven"
	PassThisRun = "pass this run"
	NonePassed  = "UNPROVEN: no journey passed"
	Off         = "OFF"
	HistoryRel  = "dogfood/journey_history.json"
	NoManifest  = "no artifact manifest (DOGFOOD_ARTIFACT_MANIFEST); pass history not recorded"
)

func ClassifySkip(message string) string {
	text := strings.TrimSpace(message)
	if strings.HasPrefix(text, "gate off:") {
		return "off"
	}
	for _, marker := range product.OffMarkers {
		if strings.Contains(text, marker) {
			return "off"
		}
	}
	return "skip"
}

type HistoryRow map[string]any

type History map[string]HistoryRow

func LoadHistory(path string) History {
	data, err := os.ReadFile(path)
	if err != nil {
		return History{}
	}
	var raw map[string]any
	if json.Unmarshal(data, &raw) != nil {
		return History{}
	}
	out := History{}
	for key, value := range raw {
		if row, ok := value.(map[string]any); ok {
			out[key] = row
		}
	}
	return out
}

func Label(name string, history History, outcome, detail string, disabled bool) string {
	if outcome == "PASS" {
		return PassThisRun
	}
	if outcome == "SKIP" {
		if disabled {
			return "disabled: " + detail
		}
		if ClassifySkip(detail) == "off" {
			return Off
		}
	}
	row, ok := history[name]
	if !ok || len(row) == 0 || stringOf(row["build"]) == "" {
		return Unproven
	}
	return strings.TrimRight(fmt.Sprintf("last pass %s %s", stringOf(row["build"]), stringOf(row["date"])), " ")
}

func FormatLine(outcome, name, detail string, history History, disabled bool) string {
	var text string
	if elapsed, failure, found := strings.Cut(detail, ": "); outcome == "FAIL" && found {
		text = fmt.Sprintf("%s  %s  (%s): %s", outcome, name, elapsed, failure)
	} else {
		text = fmt.Sprintf("%s  %s  (%s)", outcome, name, detail)
	}
	first, rest, hasRest := strings.Cut(text, "\n")
	line := fmt.Sprintf("%s  %s", first, Label(name, history, outcome, detail, disabled))
	if hasRest {
		return line + "\n" + rest
	}
	return line
}

type JourneyResult struct {
	Outcome string
	Name    string
	Detail  string
}

func Summarize(results []JourneyResult, extraFailed int) (string, int, string) {
	passed, skipped, failed := 0, 0, extraFailed
	for _, result := range results {
		switch result.Outcome {
		case "PASS":
			passed++
		case "SKIP":
			skipped++
		case "FAIL":
			failed++
		}
	}
	summary := fmt.Sprintf("%d of %d journeys passed, %d skipped, %d failed", passed, len(results), skipped, failed)
	if failed > 0 {
		return summary, 1, ""
	}
	if passed == 0 && len(results) > 0 {
		return summary, 3, NonePassed
	}
	return summary, 0, ""
}

func CampaignExit(passed, skipped, failed int) int {
	if failed > 0 {
		return 1
	}
	if passed == 0 && skipped > 0 {
		return 3
	}
	return 0
}

func RecordPass(history History, name, build, sha, date, osName string) History {
	updated := History{}
	for key, value := range history {
		updated[key] = value
	}
	updated[name] = HistoryRow{"build": build, "sha": sha, "date": date, "os": osName}
	return updated
}

func RecordPasses(history History, results []JourneyResult, build, sha, date, osName string) History {
	updated := history
	for _, result := range results {
		if result.Outcome == "PASS" {
			updated = RecordPass(updated, result.Name, build, sha, date, osName)
		}
	}
	return updated
}

func SaveHistory(path string, history History) error {
	dir := filepath.Dir(path)
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return err
	}
	keys := make([]string, 0, len(history))
	for key := range history {
		keys = append(keys, key)
	}
	sort.Strings(keys)
	text, err := marshalHistory(history, keys)
	if err != nil {
		return err
	}
	temp, err := os.CreateTemp(dir, filepath.Base(path)+".*.tmp")
	if err != nil {
		return err
	}
	tempName := temp.Name()
	cleanup := func(cause error) error {
		temp.Close()
		os.Remove(tempName)
		return cause
	}
	if _, err := temp.WriteString(text); err != nil {
		return cleanup(err)
	}
	if err := temp.Sync(); err != nil {
		return cleanup(err)
	}
	if err := temp.Close(); err != nil {
		return cleanup(err)
	}
	if err := os.Rename(tempName, path); err != nil {
		return cleanup(err)
	}
	return nil
}

func marshalHistory(history History, keys []string) (string, error) {
	var builder strings.Builder
	builder.WriteString("{")
	for i, key := range keys {
		if i > 0 {
			builder.WriteString(",")
		}
		builder.WriteString("\n ")
		name, _ := json.Marshal(key)
		builder.Write(name)
		builder.WriteString(": ")
		row, err := json.MarshalIndent(map[string]any(history[key]), " ", " ")
		if err != nil {
			return "", err
		}
		builder.Write(row)
	}
	if len(keys) > 0 {
		builder.WriteString("\n")
	}
	builder.WriteString("}\n")
	return builder.String(), nil
}

func DirtyOutsideHistory(porcelain string) bool {
	for _, line := range strings.Split(porcelain, "\n") {
		if strings.TrimSpace(line) == "" {
			continue
		}
		rest := ""
		if len(line) > 3 {
			rest = line[3:]
		}
		for _, part := range strings.Split(rest, " -> ") {
			if strings.Trim(strings.TrimSpace(part), `"`) != HistoryRel {
				return true
			}
		}
	}
	return false
}

func HistoryGitState(repo string) (string, bool, error) {
	head, err := GitRun(repo, "rev-parse", "HEAD")
	if err != nil {
		return "", false, err
	}
	status, err := GitRun(repo, "status", "--porcelain")
	if err != nil {
		return "", false, err
	}
	return strings.TrimSpace(head), DirtyOutsideHistory(status), nil
}

func LoadArtifact(manifestPath string) (map[string]any, string) {
	if manifestPath == "" {
		return nil, NoManifest
	}
	data, err := os.ReadFile(manifestPath)
	var manifest any
	if err == nil {
		err = json.Unmarshal(data, &manifest)
	}
	if err != nil {
		return nil, fmt.Sprintf("history not recorded: artifact manifest unreadable or invalid (%s): %v", manifestPath, err)
	}
	object, ok := manifest.(map[string]any)
	if !ok {
		return nil, fmt.Sprintf("history not recorded: artifact manifest is not a JSON object (%s)", manifestPath)
	}
	artifact := object
	if engine, present := object["engine"]; present {
		artifact, ok = engine.(map[string]any)
		if !ok {
			return nil, fmt.Sprintf("history not recorded: artifact manifest engine entry is not a JSON object (%s)", manifestPath)
		}
	}
	return artifact, ""
}

type RecordHistoryOptions struct {
	RepoDir      string
	ManifestPath string
	AllowStale   string
	Binary       string
	Path         string
}

func RecordHistory(opts RecordHistoryOptions, results []JourneyResult, history History) string {
	passes := 0
	for _, result := range results {
		if result.Outcome == "PASS" {
			passes++
		}
	}
	if passes == 0 {
		return "history not recorded: no journey passed"
	}
	artifact, problem := LoadArtifact(opts.ManifestPath)
	if problem != "" {
		return problem
	}
	head, dirty, err := HistoryGitState(opts.RepoDir)
	if err != nil {
		return fmt.Sprintf("history not recorded: %v", err)
	}
	if refusal := CheckFresh(artifact, head, dirty); refusal != "" {
		note := ""
		if opts.AllowStale != "" {
			note = "; DOGFOOD_ALLOW_STALE does not permit recording history"
		}
		return fmt.Sprintf("history not recorded: %s%s", refusal, note)
	}
	declared := strings.TrimSpace(stringOf(artifact["sha256"]))
	identity, err := BinaryIdentityOf(opts.Binary)
	if err != nil {
		return fmt.Sprintf("history not recorded: %v", err)
	}
	if declared != "" && strings.ToLower(strings.TrimPrefix(declared, "sha256:")) != strings.TrimPrefix(identity.SHA256, "sha256:") {
		return "history not recorded: binary sha256 differs from the artifact manifest"
	}
	date := time.Now().UTC().Format("2006-01-02")
	osName := map[string]string{"linux": "Linux", "darwin": "Darwin", "windows": "Windows"}[runtime.GOOS]
	if err := SaveHistory(opts.Path, RecordPasses(history, results, identity.SHA256, head, date, osName)); err != nil {
		return fmt.Sprintf("history not recorded: %v", err)
	}
	return fmt.Sprintf("history recorded: %d journeys at %s; %s must be committed", passes, identity.SHA256[:19], HistoryRel)
}
