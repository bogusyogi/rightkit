package agentkit

import (
	"encoding/json"
	"fmt"
	"io"
	"math"
	"os"
	"path/filepath"
	"sort"
	"strings"

	"github.com/bogusyogi/rightkit/qa/go/e2e"
)

type SessionSpend struct {
	DB       string  `json:"db"`
	Lane     string  `json:"lane"`
	Session  string  `json:"session"`
	Requests int     `json:"requests"`
	Input    int     `json:"input"`
	Cached   int     `json:"cached"`
	Created  int     `json:"created"`
	Output   int     `json:"output"`
	Model    any     `json:"model"`
	Parent   any     `json:"parent"`
	CostUSD  float64 `json:"cost_usd"`
}

type LaneSpend struct {
	Sessions    int     `json:"sessions"`
	CostUSD     float64 `json:"cost_usd"`
	Requests    int     `json:"requests"`
	Input       int     `json:"input"`
	Cached      int     `json:"cached"`
	Created     int     `json:"created"`
	Output      int     `json:"output"`
	CacheHitPct float64 `json:"cache_hit_pct"`
}

type SpendSummary struct {
	Lanes map[string]*LaneSpend `json:"lanes"`
	Total *LaneSpend            `json:"total"`
}

func SegmentedMax(values []float64) float64 {
	total, peak := 0.0, 0.0
	previous := math.NaN()
	for _, value := range values {
		if !math.IsNaN(previous) && value < previous {
			total += peak
			peak = 0
		}
		peak = math.Max(peak, value)
		previous = value
	}
	return total + peak
}

func number(value any) float64 {
	switch typed := value.(type) {
	case json.Number:
		parsed, _ := typed.Float64()
		return parsed
	case float64:
		return typed
	}
	return 0
}

func readSessions(db string) (map[string]*SessionSpend, error) {
	scratch, err := os.MkdirTemp("", "ledger-")
	if err != nil {
		return nil, err
	}
	defer os.RemoveAll(scratch)
	for _, suffix := range []string{"", "-wal", "-shm"} {
		data, err := os.ReadFile(db + suffix)
		if err != nil {
			continue
		}
		if err := os.WriteFile(filepath.Join(scratch, filepath.Base(db)+suffix), data, 0o644); err != nil {
			return nil, err
		}
	}
	copied := filepath.Join(scratch, filepath.Base(db))
	tables, err := e2e.TrySQLiteQuery(copied, "select name from sqlite_master where type='table'")
	if err != nil {
		if strings.Contains(err.Error(), "command-line tool is needed") {
			return nil, err
		}
		return map[string]*SessionSpend{}, nil
	}
	have := map[string]bool{}
	for _, row := range tables {
		have[fmt.Sprint(row["name"])] = true
	}
	if !have["events"] {
		return map[string]*SessionSpend{}, nil
	}
	rows, err := e2e.TrySQLiteQuery(copied, "select session_id, seq, kind, payload_json from events where kind in ('usageUpdated','turnUsage') order by session_id, seq")
	if err != nil {
		return nil, err
	}
	sessions := map[string]*SessionSpend{}
	usage := map[string][]float64{}
	for _, row := range rows {
		id := fmt.Sprint(row["session_id"])
		var data map[string]any
		decoder := json.NewDecoder(strings.NewReader(fmt.Sprint(row["payload_json"])))
		decoder.UseNumber()
		if decoder.Decode(&data) != nil {
			continue
		}
		session := sessions[id]
		if session == nil {
			session = &SessionSpend{}
			sessions[id] = session
		}
		if row["kind"] == "usageUpdated" {
			usage[id] = append(usage[id], number(data["costUsd"]))
		} else {
			session.Requests++
			session.Input += int(number(data["inputTokens"]))
			session.Cached += int(number(data["cachedInputTokens"]))
			session.Created += int(number(data["cacheCreationTokens"]))
			session.Output += int(number(data["outputTokens"]))
		}
	}
	if have["sessions"] {
		columns, _ := e2e.TrySQLiteQuery(copied, "pragma table_info(sessions)")
		names := map[string]bool{}
		for _, column := range columns {
			names[fmt.Sprint(column["name"])] = true
		}
		pick := func(options ...string) string {
			for _, option := range options {
				if names[option] {
					return option
				}
			}
			return ""
		}
		modelColumn, parentColumn := pick("model", "model_id", "model_slug"), pick("parent_session_id", "parent_id")
		idColumn := pick("id", "session_id")
		if idColumn != "" && (modelColumn != "" || parentColumn != "") {
			selected := []string{idColumn}
			if modelColumn != "" {
				selected = append(selected, modelColumn)
			}
			if parentColumn != "" {
				selected = append(selected, parentColumn)
			}
			found, _ := e2e.TrySQLiteQuery(copied, "select "+strings.Join(selected, ", ")+" from sessions")
			for _, row := range found {
				if session, ok := sessions[fmt.Sprint(row[idColumn])]; ok {
					if modelColumn != "" {
						session.Model = row[modelColumn]
					}
					if parentColumn != "" {
						session.Parent = row[parentColumn]
					}
				}
			}
		}
	}
	for id, session := range sessions {
		session.CostUSD = math.Round(SegmentedMax(usage[id])*1e6) / 1e6
	}
	return sessions, nil
}

func laneOf(db, root string) string {
	relative, err := filepath.Rel(root, db)
	if err != nil || strings.HasPrefix(relative, "..") {
		return filepath.Base(filepath.Dir(db))
	}
	parts := strings.Split(filepath.ToSlash(relative), "/")
	if len(parts) > 1 {
		return parts[0]
	}
	return filepath.Base(root)
}

func CollectSpend(roots []string) ([]SessionSpend, error) {
	var out []SessionSpend
	for _, root := range roots {
		var files []string
		info, err := os.Stat(root)
		if err == nil && !info.IsDir() {
			files = []string{root}
		} else {
			filepath.Walk(root, func(path string, entry os.FileInfo, err error) error {
				if err == nil && !entry.IsDir() && strings.HasSuffix(path, ".db") {
					files = append(files, path)
				}
				return nil
			})
			sort.Strings(files)
		}
		for _, db := range files {
			sessions, err := readSessions(db)
			if err != nil {
				return nil, err
			}
			var ids []string
			for id := range sessions {
				ids = append(ids, id)
			}
			sort.Strings(ids)
			for _, id := range ids {
				session := *sessions[id]
				session.DB, session.Lane, session.Session = db, laneOf(db, root), id
				out = append(out, session)
			}
		}
	}
	return out, nil
}

func SummariseSpend(rows []SessionSpend) SpendSummary {
	summary := SpendSummary{Lanes: map[string]*LaneSpend{}, Total: &LaneSpend{}}
	add := func(target *LaneSpend, row SessionSpend) {
		target.Sessions++
		target.CostUSD += row.CostUSD
		target.Requests += row.Requests
		target.Input += row.Input
		target.Cached += row.Cached
		target.Created += row.Created
		target.Output += row.Output
	}
	for _, row := range rows {
		lane := summary.Lanes[row.Lane]
		if lane == nil {
			lane = &LaneSpend{}
			summary.Lanes[row.Lane] = lane
		}
		add(lane, row)
		add(summary.Total, row)
	}
	finish := func(lane *LaneSpend) {
		lane.CostUSD = math.Round(lane.CostUSD*1e4) / 1e4
		if lane.Input > 0 {
			lane.CacheHitPct = math.Round(1000*float64(lane.Cached)/float64(lane.Input)) / 10
		}
	}
	for _, lane := range summary.Lanes {
		finish(lane)
	}
	finish(summary.Total)
	return summary
}

func SpendMarkdown(summary SpendSummary, label string) string {
	lines := []string{"# Spend ledger: " + label, "",
		"Measured from `usageUpdated.costUsd` and `turnUsage` in each lane's own databases, sub-agent sessions included.", "",
		"| lane | sessions | requests | cost USD | input tok | cache read | cache write | output tok | cache hit % |",
		"|---|---|---|---|---|---|---|---|---|"}
	var names []string
	for name := range summary.Lanes {
		names = append(names, name)
	}
	sort.Strings(names)
	row := func(name string, lane *LaneSpend) string {
		return fmt.Sprintf("| %s | %d | %d | %.4f | %d | %d | %d | %d | %s |", name, lane.Sessions, lane.Requests, lane.CostUSD,
			lane.Input, lane.Cached, lane.Created, lane.Output, formatPercent(lane.CacheHitPct))
	}
	for _, name := range names {
		lines = append(lines, row(name, summary.Lanes[name]))
	}
	lines = append(lines, row("**total**", summary.Total))
	return strings.Join(lines, "\n") + "\n"
}

func formatPercent(value float64) string {
	if value == math.Trunc(value) {
		return fmt.Sprintf("%.1f", value)
	}
	return fmt.Sprint(value)
}

type LedgerOptions struct {
	JSON, Markdown, Label string
}

func WriteLedger(roots []string, opts LedgerOptions, stdout io.Writer) (SpendSummary, error) {
	rows, err := CollectSpend(roots)
	if err != nil {
		return SpendSummary{}, err
	}
	if rows == nil {
		rows = []SessionSpend{}
	}
	summary := SummariseSpend(rows)
	if opts.JSON != "" {
		document := map[string]any{"label": opts.Label, "summary": summary, "sessions": rows}
		if err := os.WriteFile(opts.JSON, jsonIndentOne(document), 0o644); err != nil {
			return summary, err
		}
	}
	text := SpendMarkdown(summary, opts.Label)
	if opts.Markdown != "" {
		if err := os.WriteFile(opts.Markdown, []byte(text), 0o644); err != nil {
			return summary, err
		}
	}
	if stdout != nil {
		io.WriteString(stdout, text)
	}
	return summary, nil
}
