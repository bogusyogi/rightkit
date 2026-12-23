package taskset

import (
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"
)

type Record struct {
	Task            string         `json:"task"`
	Model           string         `json:"model"`
	Attempt         int            `json:"attempt"`
	Seconds         float64        `json:"seconds,omitempty"`
	RC              int            `json:"rc"`
	Cost            float64        `json:"cost"`
	Requests        int            `json:"requests"`
	ToolCalls       int            `json:"tool_calls"`
	FailedToolCalls int            `json:"failed_tool_calls"`
	FailedByTool    map[string]int `json:"failed_by_tool,omitempty"`
	Tools           map[string]int `json:"tools,omitempty"`
	Stderr          string         `json:"stderr,omitempty"`
	Passed          bool           `json:"passed"`
	HiddenTail      string         `json:"hidden_tail,omitempty"`
	DiffStat        string         `json:"diff_stat,omitempty"`
	Skipped         string         `json:"skipped,omitempty"`
	Error           string         `json:"error,omitempty"`
	Ended           string         `json:"ended,omitempty"`
}

func Report(records []Record, out, binary, mode string) (string, error) {
	lines := []string{fmt.Sprintf("# Task set: %s, mode %s", filepath.Base(binary), mode), ""}
	lines = append(lines, "| Model | Passed | Cost | Cost per pass | Requests | Tool calls | Failed tool calls | Wall (s) |",
		"|---|---|---|---|---|---|---|---|")
	modelSet := map[string]bool{}
	for _, record := range records {
		modelSet[record.Model] = true
	}
	var models []string
	for model := range modelSet {
		models = append(models, model)
	}
	sort.Strings(models)
	var summary []string
	for _, model := range models {
		var passed, requests, calls, failed int
		var cost, seconds float64
		rows := 0
		for _, record := range records {
			if record.Model != model {
				continue
			}
			rows++
			if record.Passed {
				passed++
			}
			cost += record.Cost
			calls += record.ToolCalls
			failed += record.FailedToolCalls
			requests += record.Requests
			seconds += record.Seconds
		}
		perPass := "n/a"
		if passed > 0 {
			perPass = fmt.Sprintf("$%.3f", cost/float64(passed))
		}
		failedPercent := "0"
		if calls > 0 {
			failedPercent = fmt.Sprintf("%d (%.0f%%)", failed, 100*float64(failed)/float64(calls))
		}
		lines = append(lines, fmt.Sprintf("| %s | %d of %d | $%.2f | %s | %d | %d | %s | %.0f |",
			model, passed, rows, cost, perPass, requests, calls, failedPercent, seconds))
		summary = append(summary, fmt.Sprintf("%s: %d of %d passed, $%.2f", model, passed, rows, cost))
	}
	lines = append(lines, "", "## Per task", "", "| Task | "+strings.Join(models, " | ")+" |",
		"|---|"+strings.Repeat("---|", len(models)))
	taskSet := map[string]bool{}
	for _, record := range records {
		taskSet[record.Task] = true
	}
	var tasks []string
	for task := range taskSet {
		tasks = append(tasks, task)
	}
	sort.Strings(tasks)
	for _, task := range tasks {
		var cells []string
		for _, model := range models {
			var parts []string
			for _, record := range records {
				if record.Task == task && record.Model == model {
					verdict := "fail"
					if record.Passed {
						verdict = "PASS"
					}
					parts = append(parts, fmt.Sprintf("%s $%.3f", verdict, record.Cost))
				}
			}
			cells = append(cells, strings.Join(parts, " "))
		}
		lines = append(lines, fmt.Sprintf("| %s | %s |", task, strings.Join(cells, " | ")))
	}
	byTool := map[string]int{}
	for _, record := range records {
		for name, count := range record.FailedByTool {
			byTool[name] += count
		}
	}
	if len(byTool) > 0 {
		var names []string
		for name := range byTool {
			names = append(names, name)
		}
		sort.Slice(names, func(i, j int) bool {
			if byTool[names[i]] != byTool[names[j]] {
				return byTool[names[i]] > byTool[names[j]]
			}
			return names[i] < names[j]
		})
		lines = append(lines, "", "## Failed tool calls by tool", "")
		for _, name := range names {
			lines = append(lines, fmt.Sprintf("- %s: %d", name, byTool[name]))
		}
	}
	text := strings.Join(lines, "\n") + "\n"
	if err := os.WriteFile(filepath.Join(out, "REPORT.md"), []byte(text), 0o644); err != nil {
		return "", err
	}
	if err := os.WriteFile(filepath.Join(out, "report.json"), []byte(JSONIndent(records)), 0o644); err != nil {
		return "", err
	}
	return strings.Join(summary, "; "), nil
}
