package xctest

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os/exec"
	"strings"
)

const (
	nodeTestCase = "Test Case"
	nodeFailure  = "Failure Message"
	passed       = "Passed"
)

type caseResult struct {
	name     string
	result   string
	failures []string
}

func readResults(ctx context.Context, bundle string) ([]caseResult, error) {
	var out, errOut bytes.Buffer
	cmd := exec.CommandContext(ctx, xcrunPath, "xcresulttool", "get", "test-results", "tests", "--path", bundle, "--format", "json")
	cmd.Stdout = &out
	cmd.Stderr = &errOut
	cmd.WaitDelay = waitDelay
	if err := cmd.Run(); err != nil {
		return nil, fmt.Errorf("xcresulttool: %w: %s", err, strings.TrimSpace(errOut.String()))
	}
	return parseResults(out.Bytes())
}

func parseResults(data []byte) ([]caseResult, error) {
	var root map[string]any
	if err := json.Unmarshal(data, &root); err != nil {
		return nil, fmt.Errorf("parse xcresulttool json: %w", err)
	}
	nodes, ok := root["testNodes"].([]any)
	if !ok {
		return nil, errors.New("xcresulttool json has no testNodes")
	}
	var cases []caseResult
	walkNodes(nodes, &cases)
	return cases, nil
}

func walkNodes(nodes []any, cases *[]caseResult) {
	for _, raw := range nodes {
		node, ok := raw.(map[string]any)
		if !ok {
			continue
		}
		if str(node, "nodeType") == nodeTestCase {
			*cases = append(*cases, caseResult{
				name:     strings.TrimSuffix(str(node, "name"), "()"),
				result:   str(node, "result"),
				failures: failureTexts(node),
			})
		}
		if kids, ok := node["children"].([]any); ok {
			walkNodes(kids, cases)
		}
	}
}

func failureTexts(node map[string]any) []string {
	texts := []string{}
	kids, _ := node["children"].([]any)
	for _, raw := range kids {
		child, ok := raw.(map[string]any)
		if !ok {
			continue
		}
		if str(child, "nodeType") == nodeFailure {
			texts = append(texts, str(child, "name"))
		}
		texts = append(texts, failureTexts(child)...)
	}
	return texts
}

func byName(cases []caseResult) map[string]caseResult {
	out := make(map[string]caseResult, len(cases))
	for _, c := range cases {
		prev, seen := out[c.name]
		if !seen {
			out[c.name] = c
			continue
		}
		merged := caseResult{
			name:     c.name,
			result:   prev.result,
			failures: append(append([]string{}, prev.failures...), c.failures...),
		}
		if prev.result == passed {
			merged.result = c.result
		}
		out[c.name] = merged
	}
	return out
}

func str(m map[string]any, key string) string {
	s, _ := m[key].(string)
	return s
}
