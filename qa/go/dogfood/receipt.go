package dogfood

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/e2e"
)

var Results = []string{"PASS", "FAIL", "BLOCKED", "UNSUPPORTED"}

var secretPatterns = []*regexp.Regexp{
	regexp.MustCompile(`(?i)("?(?:token|authorization|bearer|api[_-]?key|secret|password|cookie)"?\s*[:=]\s*")([^"]+)(")`),
	regexp.MustCompile(`(?i)(Bearer\s+)([A-Za-z0-9._\-]{8,})`),
}

var scalarKeys = SetOf("case", "result", "route", "issue", "schema")

var sectionKeys = SetOf("build", "host", "isolation", "preconditions", "observation", "state_proof", "secret_proof", "cleanup")

var evidenceKeys = SetOf(
	"recordedAt", "exe", "artifact", "installedPinned", "info", "os", "arch", "python",
	"home", "db", "workspace", "daemon_pid", "owned_cli_pids",
	"fixture", "provider", "providerConfig", "permissionMode", "sessionId",
	"harness_never_calls_capability",
	"rc", "secs", "stdout", "stderr", "stdout_head", "stderr_len", "stdout_is_json",
	"health_status", "status_rc", "status_secs", "openapi_ops", "source_available",
	"providerRequests", "provider_turns", "toolResultsById", "toolResultReturned",
	"tool_result_returned_to_model", "matrix", "durable_oracle", "sampleErrors",
	"checkContent", "events", "eventsBefore", "eventsAfter", "noDuplicateRepair",
	"ownedProcessSamples", "proc_stats", "daemon_alive_after_turn",
	"effect_landed", "effect_content_matches", "marker_path",
	"ownedCliPid", "ownedCliPids", "ownedCliAliveAfterTeardown", "still_alive",
	"mutations",
)

func SetOf(items ...string) map[string]bool {
	out := make(map[string]bool, len(items))
	for _, item := range items {
		out[item] = true
	}
	return out
}

func blank(value any) any {
	switch typed := value.(type) {
	case map[string]any:
		out := make(map[string]any, len(typed))
		for key, inner := range typed {
			out[key] = blank(inner)
		}
		return out
	case []any:
		out := make([]any, len(typed))
		for i, inner := range typed {
			out[i] = blank(inner)
		}
		return out
	default:
		return ""
	}
}

func KeepEvidence(value any) any {
	typed, ok := value.(map[string]any)
	if !ok {
		return value
	}
	kept := make(map[string]any, len(typed))
	for key, inner := range typed {
		switch {
		case evidenceKeys[key] || scalarKeys[key]:
			kept[key] = inner
		case sectionKeys[key]:
			kept[key] = KeepEvidence(inner)
		default:
			kept[key] = blank(inner)
		}
	}
	return kept
}

func Redact(text string) string {
	text = secretPatterns[0].ReplaceAllString(text, `${1}<redacted>${3}`)
	return secretPatterns[1].ReplaceAllString(text, `${1}<redacted>`)
}

type Receipt struct {
	Case          string
	Result        string
	Build         map[string]any
	Host          map[string]any
	Isolation     map[string]any
	Route         string
	Preconditions map[string]any
	Observation   map[string]any
	StateProof    map[string]any
	SecretProof   map[string]any
	Cleanup       map[string]any
	Issue         string
	Schema        string
}

func NewReceipt(receipt Receipt) (*Receipt, error) {
	valid := false
	for _, result := range Results {
		if receipt.Result == result {
			valid = true
		}
	}
	if !valid {
		return nil, fmt.Errorf("invalid result %q; allowed %v", receipt.Result, Results)
	}
	if strings.TrimSpace(receipt.Case) == "" {
		return nil, errors.New("receipt case is required")
	}
	if (receipt.Result == "FAIL" || receipt.Result == "BLOCKED") && strings.TrimSpace(receipt.Issue) == "" {
		return nil, fmt.Errorf("%s receipt must name a blocker/issue", receipt.Result)
	}
	if receipt.Schema == "" {
		receipt.Schema = schemaName("receipt")
	}
	for _, section := range []*map[string]any{&receipt.Build, &receipt.Host, &receipt.Isolation, &receipt.Preconditions,
		&receipt.Observation, &receipt.StateProof, &receipt.SecretProof, &receipt.Cleanup} {
		if *section == nil {
			*section = map[string]any{}
		}
	}
	if _, present := receipt.Build["recordedAt"]; !present {
		receipt.Build["recordedAt"] = time.Now().UTC().Format("2006-01-02T15:04:05Z")
	}
	return &receipt, nil
}

func (r *Receipt) asMap() (map[string]any, error) {
	raw := map[string]any{
		"case": r.Case, "result": r.Result, "build": r.Build, "host": r.Host, "isolation": r.Isolation,
		"route": r.Route, "preconditions": r.Preconditions, "observation": r.Observation,
		"state_proof": r.StateProof, "secret_proof": r.SecretProof, "cleanup": r.Cleanup,
		"issue": r.Issue, "schema": r.Schema,
	}
	encoded, err := json.Marshal(raw)
	if err != nil {
		return nil, err
	}
	var normalized any
	if err := json.Unmarshal(encoded, &normalized); err != nil {
		return nil, err
	}
	return KeepEvidence(normalized).(map[string]any), nil
}

func (r *Receipt) ToJSON() (map[string]any, error) {
	kept, err := r.asMap()
	if err != nil {
		return nil, err
	}
	encoded, err := json.Marshal(kept)
	if err != nil {
		return nil, err
	}
	var out map[string]any
	if err := json.Unmarshal([]byte(Redact(string(encoded))), &out); err != nil {
		return nil, err
	}
	return out, nil
}

type ReceiptStore struct {
	RunDir   string
	Receipts []*Receipt
}

func NewReceiptStore(runDir string) (*ReceiptStore, error) {
	if err := os.MkdirAll(runDir, 0o755); err != nil {
		return nil, err
	}
	return &ReceiptStore{RunDir: runDir}, nil
}

func (s *ReceiptStore) Record(receipt *Receipt) error {
	s.Receipts = append(s.Receipts, receipt)
	body, err := receipt.ToJSON()
	if err != nil {
		return err
	}
	encoded, err := json.MarshalIndent(body, "", "  ")
	if err != nil {
		return err
	}
	return os.WriteFile(filepath.Join(s.RunDir, receipt.Case+".json"), encoded, 0o644)
}

func (s *ReceiptStore) Tally() map[string]int {
	tally := map[string]int{}
	for _, result := range Results {
		tally[result] = 0
	}
	for _, receipt := range s.Receipts {
		tally[receipt.Result]++
	}
	return tally
}

func (s *ReceiptStore) WriteRunRecord(header map[string]any) (string, error) {
	record := map[string]any{}
	for key, value := range header {
		record[key] = value
	}
	if _, present := record["schema"]; !present {
		record["schema"] = schemaName("run")
	}
	record["tally"] = s.Tally()
	cases := make([]string, 0, len(s.Receipts))
	for _, receipt := range s.Receipts {
		cases = append(cases, receipt.Case)
	}
	record["cases"] = cases
	encoded, err := json.MarshalIndent(record, "", "  ")
	if err != nil {
		return "", err
	}
	path := filepath.Join(s.RunDir, "run-record.json")
	return path, os.WriteFile(path, encoded, 0o644)
}

func schemaName(kind string) string {
	return e2e.Current().BinaryName + ".dogfood." + kind + ".v2"
}
