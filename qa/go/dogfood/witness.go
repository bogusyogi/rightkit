package dogfood

import (
	"encoding/json"
	"fmt"
	"strings"

	"github.com/bogusyogi/rightkit/qa/go/e2e"
)

type ToolWitnessResult struct {
	Requests    []map[string]any
	ToolResults []map[string]any
	ByID        map[string]string
}

func contentText(value any) string {
	if value == nil {
		return "None"
	}
	if text, ok := value.(string); ok {
		return text
	}
	encoded, _ := json.Marshal(value)
	return string(encoded)
}

func ToolWitness(requests []map[string]any, promptID string) ToolWitnessResult {
	result := ToolWitnessResult{ByID: map[string]string{}}
	needle := fmt.Sprintf("prompt_id=%s", promptID)
	for _, request := range requests {
		messages, _ := request["messages"].([]any)
		qualifies := false
		for _, raw := range messages {
			message := e2e.AsMap(raw)
			if message["role"] == "user" && strings.Contains(contentText(message["content"]), needle) {
				qualifies = true
			}
		}
		if !qualifies {
			continue
		}
		result.Requests = append(result.Requests, request)
		for _, raw := range messages {
			message := e2e.AsMap(raw)
			if message["role"] == "tool" {
				result.ToolResults = append(result.ToolResults, message)
			}
		}
	}
	for _, message := range result.ToolResults {
		result.ByID[stringOfNone(message["tool_call_id"])] = contentText(message["content"])
	}
	return result
}

func stringOfNone(value any) string {
	if value == nil {
		return "None"
	}
	return fmt.Sprint(value)
}
