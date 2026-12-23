package dogfood

import (
	"bufio"
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"reflect"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/bogusyogi/rightkit/qa/go/e2e"
)

var (
	hex64          = regexp.MustCompile(`^[0-9a-f]{64}$`)
	sessionIDShape = regexp.MustCompile(`^[A-Za-z0-9_-]{1,160}$`)
)

type EventRow struct {
	Seq     int64
	Kind    string
	Payload string
}

func QueryEventRows(database string, query string) ([]EventRow, bool) {
	if info, err := os.Stat(database); err != nil || info.IsDir() {
		return nil, false
	}
	rows, err := e2e.TrySQLiteQuery(database, query)
	if err != nil {
		return nil, false
	}
	out := make([]EventRow, 0, len(rows))
	for _, row := range rows {
		var seq int64
		if number, ok := row["seq"].(json.Number); ok {
			seq, _ = number.Int64()
		}
		kind, _ := row["kind"].(string)
		payload, _ := row["payload_json"].(string)
		out = append(out, EventRow{Seq: seq, Kind: kind, Payload: payload})
	}
	return out, true
}

func decodeObject(payload string) (map[string]any, bool) {
	var decoded any
	if err := json.Unmarshal([]byte(payload), &decoded); err != nil {
		return nil, false
	}
	object, ok := decoded.(map[string]any)
	return object, ok
}

func eventKindOf(event map[string]any, fallback string) string {
	if kind, present := event["$kind"]; present {
		return stringOf(kind)
	}
	return fallback
}

func firstPresent(object map[string]any, keys ...string) any {
	for _, key := range keys {
		if value, present := object[key]; present {
			return value
		}
	}
	return nil
}

func LoadRecords(path string) ([]map[string]any, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	var rows []map[string]any
	for _, line := range strings.Split(string(data), "\n") {
		var row map[string]any
		if json.Unmarshal([]byte(line), &row) == nil && row != nil {
			rows = append(rows, row)
		}
	}
	return rows, nil
}

func SessionsForMarker(database, marker string) []string {
	rows, ok := QueryEventRows(database, "select seq, kind, payload_json from events order by seq")
	if !ok {
		return nil
	}
	var sessions []string
	for _, row := range rows {
		event, valid := decodeObject(row.Payload)
		if !valid {
			continue
		}
		if event["$kind"] == "userMessageSubmitted" && strings.Contains(stringOf(event["text"]), marker) {
			if session := firstPresent(event, "session_id", "sessionId"); truthy(session) {
				sessions = append(sessions, stringOf(session))
			}
		}
	}
	return sessions
}

func wholeNumber(value any) (int64, bool) {
	number, ok := value.(float64)
	if !ok || number != float64(int64(number)) {
		return 0, false
	}
	return int64(number), true
}

func isRelativeTo(path, base string) bool {
	relative, err := filepath.Rel(base, path)
	return err == nil && relative != ".." && !strings.HasPrefix(relative, ".."+string(filepath.Separator))
}

func ReadCanonicalToolOutput(output any, workspace string, expectedOperation string, expectedEnvelope string, requireComplete bool) (map[string]any, string, bool) {
	object, ok := output.(map[string]any)
	if !ok {
		return nil, "", false
	}
	outputID, idOK := object["id"].(string)
	contentHash, hashOK := object["contentHash"].(string)
	if !idOK || !hashOK {
		return nil, "", false
	}
	normalized := strings.TrimPrefix(contentHash, "sha256:")
	if !hex64.MatchString(normalized) {
		return nil, "", false
	}
	sizeBytes, sizeOK := wholeNumber(object["sizeBytes"])
	if !sizeOK || sizeBytes < 0 || sizeBytes > 1_000_000 {
		return nil, "", false
	}
	fixture, err := filepath.EvalSymlinks(workspace)
	if err != nil {
		return nil, "", false
	}
	if info, statErr := os.Stat(fixture); statErr != nil || !info.IsDir() {
		return nil, "", false
	}
	var content []byte
	if object["truncated"] == true {
		if object["kind"] != "tool_output" || object["retrievable"] != true || !hex64.MatchString(outputID) || outputID != normalized {
			return nil, "", false
		}
		toolResults, resolveErr := filepath.EvalSymlinks(filepath.Join(fixture, product.Provider.WorkspaceDir, "tool-results"))
		if resolveErr != nil || !isRelativeTo(toolResults, fixture) {
			return nil, "", false
		}
		if info, statErr := os.Stat(toolResults); statErr != nil || !info.IsDir() {
			return nil, "", false
		}
		resolvedPath, resolveErr := filepath.EvalSymlinks(filepath.Join(toolResults, outputID+".txt"))
		if resolveErr != nil || filepath.Dir(resolvedPath) != toolResults || !isRelativeTo(resolvedPath, fixture) {
			return nil, "", false
		}
		info, statErr := os.Stat(resolvedPath)
		if statErr != nil || info.Size() != sizeBytes {
			return nil, "", false
		}
		file, openErr := os.Open(resolvedPath)
		if openErr != nil {
			return nil, "", false
		}
		content, _ = io.ReadAll(io.LimitReader(file, 1_000_001))
		file.Close()
	} else {
		if object["truncated"] != false || object["retrievable"] != false || object["kind"] != "tool_output_inline" || outputID != "sha256:"+normalized {
			return nil, "", false
		}
		preview, previewOK := object["preview"].(string)
		if !previewOK {
			return nil, "", false
		}
		content = []byte(preview)
	}
	sum := sha256.Sum256(content)
	if int64(len(content)) != sizeBytes || hex.EncodeToString(sum[:]) != normalized {
		return nil, "", false
	}
	if !utf8.Valid(content) {
		return nil, "", false
	}
	canonical, valid := decodeObject(string(content))
	if !valid || canonical["operation"] != expectedEnvelope {
		return nil, "", false
	}
	result, resultOK := canonical["result"].(map[string]any)
	if !resultOK || result["kind"] != "success" {
		return nil, "", false
	}
	data, dataOK := result["data"].(map[string]any)
	if !dataOK {
		return nil, "", false
	}
	if expectedEnvelope == product.Provider.RecallEnvelope && (data["state"] != "complete" || data["operation"] != expectedOperation) {
		return nil, "", false
	}
	if expectedEnvelope == product.Provider.ReadTool {
		complete, isBool := data["complete"].(bool)
		if !isBool || (requireComplete && !complete) {
			return nil, "", false
		}
	}
	preview := stringOf(object["preview"])
	if _, present := object["preview"]; !present || object["preview"] == nil {
		preview = ""
	}
	if len([]rune(preview)) > 512 {
		preview = string([]rune(preview)[:512])
	}
	operation := data["operation"]
	if _, present := data["operation"]; !present {
		operation = expectedOperation
	}
	state := data["state"]
	if _, present := data["state"]; !present {
		state = nil
		if data["complete"] == true {
			state = "complete"
		}
	}
	metadata := map[string]any{
		"id": outputID, "kind": object["kind"], "sizeBytes": sizeBytes, "contentHash": contentHash,
		"truncated": object["truncated"], "retrievable": object["retrievable"], "preview": preview,
		"envelopeOperation": canonical["operation"], "resultKind": result["kind"], "operation": operation, "state": state,
	}
	encoded, _ := marshalNoEscape(data)
	return metadata, encoded, true
}

func marshalNoEscape(value any) (string, error) {
	var buffer bytes.Buffer
	encoder := json.NewEncoder(&buffer)
	encoder.SetEscapeHTML(false)
	if err := encoder.Encode(value); err != nil {
		return "", err
	}
	return strings.TrimRight(buffer.String(), "\n"), nil
}

func SuccessfulMembraneReads(database, sessionID, workspace string) map[string]any {
	empty := map[string]any{"pairedCalls": map[string]any{}, "returnedEvidence": false}
	rows, ok := QueryEventRows(database, "select seq, kind, payload_json from events where session_id="+e2e.SQLQuote(sessionID)+" order by seq")
	if !ok {
		return empty
	}
	started := map[string]string{}
	completed := map[string]map[string]any{}
	var observed []map[string]any
	for _, row := range rows {
		event, valid := decodeObject(row.Payload)
		if !valid {
			continue
		}
		switch eventKindOf(event, row.Kind) {
		case "toolCallStarted":
			call := asMap(event["call"])
			callID, name := call["id"], call["name"]
			if truthy(callID) && truthy(name) {
				observed = append(observed, map[string]any{"toolCallId": stringOf(callID), "name": stringOf(name)})
			}
			if truthy(callID) && (name == product.Provider.RecallTool || name == product.Provider.SearchTool) {
				started[stringOf(callID)] = stringOf(name)
			}
		case "toolResultAdded":
			result := asMap(event["result"])
			if callID := firstPresent(result, "toolCallId", "tool_call_id"); truthy(callID) {
				completed[stringOf(callID)] = result
			}
		}
	}
	paired := map[string]any{}
	evidence := map[string]string{}
	startedIDs := make([]string, 0, len(started))
	for callID := range started {
		startedIDs = append(startedIDs, callID)
	}
	sort.Strings(startedIDs)
	for _, callID := range startedIDs {
		name := started[callID]
		result, present := completed[callID]
		if !present || len(result) == 0 || result["$kind"] != "tool" {
			continue
		}
		isError := firstPresent(result, "isError", "is_error")
		if isError == nil {
			isError = true
		}
		if isError != false {
			continue
		}
		expectedOperation := map[string]string{product.Provider.RecallTool: "recall", product.Provider.SearchTool: "search"}[name]
		metadata, fullText, readable := ReadCanonicalToolOutput(result["output"], workspace, expectedOperation, product.Provider.RecallEnvelope, true)
		if !readable {
			continue
		}
		paired[name] = map[string]any{"toolCallId": callID, "isError": false, "summary": stringOf(result["summary"]), "output": metadata}
		evidence[name] = fullText
	}
	recall, search := evidence[product.Provider.RecallTool], evidence[product.Provider.SearchTool]
	target := true
	for _, marker := range product.Provider.RecallTargets {
		target = target && strings.Contains(recall, marker) && strings.Contains(search, marker)
	}
	_, hasRecall := paired[product.Provider.RecallTool]
	_, hasSearch := paired[product.Provider.SearchTool]
	returned := hasRecall && hasSearch && target
	for _, call := range observed {
		result, present := completed[stringOf(call["toolCallId"])]
		call["resultPresent"] = present
		if present && len(result) > 0 {
			call["resultKind"] = result["$kind"]
			call["isError"] = firstPresent(result, "isError", "is_error")
			name := stringOf(call["name"])
			if name == "tool_search" || name == product.Provider.RecallTool || name == product.Provider.SearchTool {
				summary := stringOf(result["summary"])
				if len([]rune(summary)) > 1000 {
					summary = string([]rune(summary)[:1000])
				}
				call["summary"] = summary
				if output, isObject := result["output"].(map[string]any); isObject {
					metadata := map[string]any{}
					for _, key := range []string{"kind", "id", "sizeBytes", "contentHash", "truncated", "retrievable"} {
						metadata[key] = output[key]
					}
					call["outputMetadata"] = metadata
				}
			}
		}
	}
	observedList := make([]any, len(observed))
	for i, call := range observed {
		observedList[i] = call
	}
	return map[string]any{"pairedCalls": paired, "returnedEvidence": returned, "observedCalls": observedList}
}

type AdaptExpected struct {
	MemoryID    string
	ScopeID     string
	ContentHash string
	Record      map[string]any
}

type adaptPage struct {
	content string
	next    any
	total   int64
	callID  string
	output  map[string]any
}

func SuccessfulAdaptRead(database, sessionID, workspace string, expected AdaptExpected, submission string) (map[string]any, error) {
	evidence := map[string]any{"pairedCalls": map[string]any{}, "returnedEvidence": false, "replyDiagnostics": []any{},
		"verifiedHelped": false, "fullRecordModelExposure": false}
	rows, ok := QueryEventRows(database, "select seq, kind, payload_json from events where session_id="+e2e.SQLQuote(sessionID)+" order by seq")
	if !ok {
		return nil, errors.New("the event database could not be read for the adapt exposure check")
	}
	fence := int64(-1)
	hasFence := false
	started := map[string]float64{}
	recoveredAt := int64(-1)
	hasRecovered := false
	var qualifiedReply map[string]any
	expectedHash := strings.TrimPrefix(expected.ContentHash, "sha256:")
	pages := map[int64]adaptPage{}
	var diagnostics []any
	for _, row := range rows {
		event, valid := decodeObject(row.Payload)
		if !valid {
			return nil, fmt.Errorf("event seq %d payload is not a JSON object", row.Seq)
		}
		kind := eventKindOf(event, row.Kind)
		if kind == "userMessageSubmitted" && strings.Contains(stringOf(event["text"]), submission) {
			fence, hasFence = row.Seq, true
		}
		if !hasFence || row.Seq <= fence {
			continue
		}
		switch kind {
		case "toolCallStarted":
			call := asMap(event["call"])
			if call["name"] != product.Provider.ReadTool {
				continue
			}
			raw := firstPresent(call, "argumentsJson", "arguments_json")
			if raw == nil {
				raw = "{}"
			}
			args, argsValid := decodeObject(stringOf(raw))
			if !argsValid {
				return nil, fmt.Errorf("tool call %v arguments are not a JSON object", call["id"])
			}
			if args["id"] == expected.MemoryID && strings.TrimPrefix(stringOf(args["expectedContentHash"]), "sha256:") == expectedHash {
				offset, _ := args["offset"].(float64)
				started[stringOf(call["id"])] = offset
			}
		case "toolResultAdded":
			result := asMap(event["result"])
			callID := stringOf(firstPresent(result, "toolCallId", "tool_call_id"))
			startedOffset, isStarted := started[callID]
			isError := firstPresent(result, "isError", "is_error")
			if isError == nil {
				isError = true
			}
			if !isStarted || result["$kind"] != "tool" || isError != false {
				continue
			}
			metadata, text, readable := ReadCanonicalToolOutput(result["output"], workspace, "get", product.Provider.ReadTool, false)
			if !readable {
				continue
			}
			data, _ := decodeObject(text)
			content, contentIsString := data["content"].(string)
			if data["id"] != expected.MemoryID || data["scopeId"] != expected.ScopeID ||
				strings.TrimPrefix(stringOf(data["contentHash"]), "sha256:") != expectedHash ||
				data["offset"] != startedOffset || metadata["truncated"] != false || !contentIsString {
				continue
			}
			offset, offsetOK := wholeNumber(data["offset"])
			total, totalOK := wholeNumber(data["totalChars"])
			if !offsetOK || offset < 0 || !totalOK || total < 0 || data["pageComplete"] != true {
				continue
			}
			end := offset + int64(utf8.RuneCountInString(content))
			var following any
			if next, present := data["nextOffset"]; present {
				following = next
			}
			wantNext := any(nil)
			if end < total {
				wantNext = float64(end)
			}
			complete, _ := data["complete"].(bool)
			totalsDiffer := false
			for _, page := range pages {
				if page.total != total {
					totalsDiffer = true
				}
			}
			if end > total || !reflect.DeepEqual(following, wantNext) || complete != (offset == 0 && end == total) || totalsDiffer {
				continue
			}
			if existing, present := pages[offset]; present && existing.content != content {
				continue
			}
			pages[offset] = adaptPage{content: content, next: following, total: total, callID: callID, output: metadata}
			var parts []string
			cursor := int64(0)
			assembled := false
			for i := 0; i < 16; i++ {
				page, present := pages[cursor]
				if !present {
					break
				}
				parts = append(parts, page.content)
				if page.next == nil {
					assembled = true
					break
				}
				nextOffset, _ := wholeNumber(page.next)
				if nextOffset <= cursor {
					break
				}
				cursor = nextOffset
			}
			full := strings.Join(parts, "")
			sum := sha256.Sum256([]byte(full))
			if !assembled || hex.EncodeToString(sum[:]) != expectedHash {
				continue
			}
			var decoded any
			if json.Unmarshal([]byte(full), &decoded) != nil || !reflect.DeepEqual(decoded, any(expected.Record)) {
				continue
			}
			recoveredAt, hasRecovered = row.Seq, true
			offsets := make([]int64, 0, len(pages))
			for key := range pages {
				offsets = append(offsets, key)
			}
			sort.Slice(offsets, func(i, j int) bool { return offsets[i] < offsets[j] })
			var pageList []any
			for _, key := range offsets {
				page := pages[key]
				pageList = append(pageList, map[string]any{"offset": key, "nextOffset": page.next, "toolCallId": page.callID, "output": page.output})
			}
			asMap(evidence["pairedCalls"])[product.Provider.ReadTool] = map[string]any{
				"toolCallId": callID, "memoryId": expected.MemoryID, "contentHash": expected.ContentHash, "fullBytes": len([]byte(full)),
				"reviewedRecordExact": true, "pages": pageList,
			}
			evidence["fullRecordModelExposure"] = true
		case "assistantMessageCompleted":
			if !hasRecovered || row.Seq <= recoveredAt {
				continue
			}
			message := asMap(event["message"])
			response := stringOf(message["content"])
			if _, present := message["content"]; !present {
				response = ""
			}
			words := len(strings.Fields(response))
			lower := strings.ToLower(response)
			checks := map[string]bool{
				"exactRule":        strings.Contains(response, stringOf(expected.Record["rule"])),
				"completionMarker": strings.Contains(response, strings.Replace(submission, product.Provider.CasePrefix, product.Provider.DonePrefix, 1)),
				"concise":          words <= 80,
				"usefulAnswer":     usefulAnswer(lower),
			}
			if len(diagnostics) < 8 {
				text := response
				if len([]rune(text)) > 1600 {
					text = string([]rune(text)[:1600])
				}
				diagnostics = append(diagnostics, map[string]any{"seq": row.Seq, "words": words, "checks": checks, "text": text})
				evidence["replyDiagnostics"] = diagnostics
			}
			if message["$kind"] == "assistant" && checks["exactRule"] && checks["completionMarker"] && checks["concise"] && checks["usefulAnswer"] {
				qualifiedReply = map[string]any{"seq": row.Seq, "text": response, "words": words}
			}
		case "sessionTurnFinished":
			if event["status"] == "completed" && qualifiedReply != nil && row.Seq > qualifiedReply["seq"].(int64) {
				evidence["returnedEvidence"] = true
				evidence["ruleReturnedInCompletedReply"] = true
				evidence["conciseUsefulAnswer"] = true
				evidence["completedReply"] = qualifiedReply
			}
		}
	}
	return evidence, nil
}

func CompletedProviderResponse(database, sessionID, marker, additionalMarker, submissionMarker string) bool {
	if info, err := os.Stat(database); err != nil || info.IsDir() {
		return false
	}
	fence := int64(-1)
	if submissionMarker != "" {
		query := "select max(seq) as seq from events where session_id=" + e2e.SQLQuote(sessionID) +
			" and payload_json like " + e2e.SQLQuote("%"+submissionMarker+"%") +
			` and json_extract(payload_json, '$."$kind"')='userMessageSubmitted'`
		found, err := e2e.TrySQLiteQuery(database, query)
		if err != nil || len(found) == 0 {
			return false
		}
		number, isNumber := found[0]["seq"].(json.Number)
		if !isNumber {
			return false
		}
		fence, _ = number.Int64()
	}
	rows, ok := QueryEventRows(database, fmt.Sprintf("select seq, kind, payload_json from events where session_id=%s and seq>%d order by seq", e2e.SQLQuote(sessionID), fence))
	if !ok {
		return false
	}
	assistantMarker := false
	for _, row := range rows {
		event, valid := decodeObject(row.Payload)
		if !valid {
			continue
		}
		switch eventKindOf(event, row.Kind) {
		case "assistantMessageCompleted":
			message := asMap(event["message"])
			content := stringOf(message["content"])
			if _, present := message["content"]; !present {
				content = ""
			}
			if message["$kind"] == "assistant" && strings.Contains(content, marker) && (additionalMarker == "" || strings.Contains(content, additionalMarker)) {
				assistantMarker = true
			}
		case "sessionTurnFinished":
			if assistantMarker && event["status"] == "completed" {
				return true
			}
			assistantMarker = false
		case "userMessageSubmitted":
			assistantMarker = false
		}
	}
	return false
}

func CancelledProviderTurn(database, sessionID string) bool {
	rows, ok := QueryEventRows(database, "select seq, kind, payload_json from events where session_id="+e2e.SQLQuote(sessionID)+" order by seq")
	if !ok {
		return false
	}
	for _, row := range rows {
		event, valid := decodeObject(row.Payload)
		if valid && eventKindOf(event, row.Kind) == "sessionTurnFinished" && event["status"] == "cancelled" {
			return true
		}
	}
	return false
}

func truncateRunes(text string, limit int) string {
	if runes := []rune(text); len(runes) > limit {
		return string(runes[:limit])
	}
	return text
}

func BoundedSessionDiagnostics(database, sessionID string) []any {
	if sessionID == "" {
		return nil
	}
	rows, ok := QueryEventRows(database, "select seq, kind, payload_json from events where session_id="+e2e.SQLQuote(sessionID)+" order by seq desc limit 80")
	if !ok {
		return nil
	}
	var diagnostics []any
	for i := len(rows) - 1; i >= 0; i-- {
		event, valid := decodeObject(rows[i].Payload)
		if !valid {
			continue
		}
		kind := eventKindOf(event, rows[i].Kind)
		item := map[string]any{"eventKind": kind}
		if status, isString := event["status"].(string); isString {
			item["status"] = truncateRunes(status, 80)
		}
		if kind == "assistantMessageCompleted" {
			message := asMap(event["message"])
			if content, isString := message["content"].(string); message["$kind"] == "assistant" && isString {
				item["assistantExcerpt"] = truncateRunes(content, 400)
			}
		}
		if kind == "runFailed" || kind == "runInterrupted" {
			if text, isString := event["error"].(string); isString {
				item["errorExcerpt"] = truncateRunes(text, 400)
			}
		}
		diagnostics = append(diagnostics, item)
	}
	if len(diagnostics) > 32 {
		diagnostics = diagnostics[len(diagnostics)-32:]
	}
	return diagnostics
}

func RuntimePhaseSnapshot(home string, sessionIDs []string) map[string]any {
	path := filepath.Join(home, "apps", product.Name, product.Provider.RuntimeSnapshot)
	info, err := os.Stat(path)
	if err != nil || info.IsDir() {
		return map[string]any{"available": false, "spans": []any{}}
	}
	if info.Size() > 8_000_000 {
		return map[string]any{"available": true, "omitted": "snapshot exceeds 8 MB bound", "spans": []any{}}
	}
	data, err := os.ReadFile(path)
	var snapshot map[string]any
	if err != nil || json.Unmarshal(data, &snapshot) != nil {
		return map[string]any{"available": false, "spans": []any{}}
	}
	wanted := map[string]bool{}
	for _, id := range sessionIDs {
		wanted[id] = true
	}
	spans := []any{}
	for _, raw := range listAny(snapshot["spans"]) {
		row, isObject := raw.(map[string]any)
		if !isObject {
			continue
		}
		if session, _ := row["sessionId"].(string); !wanted[session] {
			continue
		}
		span := map[string]any{}
		for _, pair := range [][2]string{{"sessionId", "sessionId"}, {"spanId", "id"}, {"parentSpanId", "parentId"}, {"turnId", "turnId"},
			{"phase", "phase"}, {"status", "status"}, {"startedAt", "startedAt"}, {"endedAt", "endedAt"}} {
			value := row[pair[1]]
			if _, isString := value.(string); isString || value == nil {
				span[pair[0]] = value
			}
		}
		spans = append(spans, span)
	}
	matching := len(spans)
	if len(spans) > 64 {
		spans = spans[len(spans)-64:]
	}
	return map[string]any{"available": true, "matchingSpanCount": matching, "spans": spans}
}

func listAny(value any) []any {
	list, _ := value.([]any)
	return list
}

func JournalDiagnostics(home string, sessionIDs []string) map[string]any {
	dir := filepath.Join(home, "apps", product.Name, "journals")
	result := map[string]any{}
	for _, sessionID := range sessionIDs {
		if !sessionIDShape.MatchString(sessionID) {
			continue
		}
		path := filepath.Join(dir, sessionID+".journal")
		info, err := os.Stat(path)
		if err != nil {
			result[sessionID] = map[string]any{"available": false, "events": []any{}}
			continue
		}
		if info.Size() > 256_000 {
			result[sessionID] = map[string]any{"available": true, "omitted": "journal exceeds 256 KB bound", "events": []any{}}
			continue
		}
		data, readErr := os.ReadFile(path)
		if readErr != nil {
			result[sessionID] = map[string]any{"available": false, "events": []any{}}
			continue
		}
		lines := strings.Split(string(data), "\n")
		if len(lines) > 0 && lines[len(lines)-1] == "" {
			lines = lines[:len(lines)-1]
		}
		if len(lines) > 64 {
			lines = lines[len(lines)-64:]
		}
		events := []any{}
		for _, line := range lines {
			row, valid := decodeObject(line)
			if !valid {
				continue
			}
			kind, _ := row["kind"].(string)
			if (kind != "run_start" && kind != "run_end") || row["session_id"] != sessionID {
				continue
			}
			entry := map[string]any{"kind": kind, "turnId": nil, "timestamp": nil, "success": nil}
			if turn, isString := row["turn_id"].(string); isString {
				entry["turnId"] = turn
			}
			if stamp, isString := row["ts"].(string); isString {
				entry["timestamp"] = stamp
			}
			if success, isBool := row["success"].(bool); isBool {
				entry["success"] = success
			}
			events = append(events, entry)
		}
		if len(events) > 32 {
			events = events[len(events)-32:]
		}
		result[sessionID] = map[string]any{"available": true, "events": events}
	}
	return result
}

func CommittedSessionRoute(database, sessionID string) map[string]any {
	rows, err := e2e.TrySQLiteQuery(database, "select config_json from sessions where id="+e2e.SQLQuote(sessionID))
	if err != nil || len(rows) == 0 {
		return nil
	}
	text, isString := rows[0]["config_json"].(string)
	if !isString {
		return nil
	}
	config, valid := decodeObject(text)
	if !valid {
		return nil
	}
	route := map[string]any{"model": config["model"], "providerId": config["providerId"], "effort": config["effort"], "inferenceSelection": nil}
	if selection, isObject := config["inferenceSelection"].(map[string]any); isObject {
		route["inferenceSelection"] = map[string]any{
			"authority": selection["authority"], "connectionId": selection["connectionId"],
			"protocol": selection["protocol"], "modelId": selection["modelId"],
		}
	}
	return route
}

func CanonicalRepositoryID(root string) (string, error) {
	resolved, err := filepath.EvalSymlinks(root)
	if err != nil {
		return "", err
	}
	if resolved, err = filepath.Abs(resolved); err != nil {
		return "", err
	}
	value := strings.ReplaceAll(resolved, "\\", "/")
	value = strings.TrimPrefix(value, "//?/")
	value = strings.ReplaceAll(value, ":", "-")
	value = strings.Trim(strings.ReplaceAll(value, "/", "-"), "-")
	if len(value) > 1 && value[0] >= 'a' && value[0] <= 'z' && value[1] == '-' {
		value = strings.ToUpper(value[:1]) + value[1:]
	}
	if value == "" {
		return "global", nil
	}
	return value, nil
}

func DeliveryAcknowledgements(database, sessionID, repositoryID, installationID string) []map[string]any {
	query := "select installation_id, repository_id, request_id, trace_id, task_id, session_id, context_epoch, publication_id, " +
		"representation_digest, packet_digest, host_serialized_digest, acknowledged_at_unix from delivery_acknowledgements where session_id=" +
		e2e.SQLQuote(sessionID) + " and repository_id=" + e2e.SQLQuote(repositoryID) + " order by acknowledged_at_unix"
	if info, err := os.Stat(database); err != nil || info.IsDir() {
		return nil
	}
	rows, err := e2e.TrySQLiteQuery(database, query)
	if err != nil {
		return nil
	}
	var kept []map[string]any
	for _, row := range rows {
		if stringOf(row["installation_id"]) == installationID && truthy(row["host_serialized_digest"]) {
			kept = append(kept, row)
		}
	}
	return kept
}

type RecordingNvidiaProxy struct {
	Port         int
	evidencePath string
	apiKey       string
	model        string
	upstream     string
	mu           sync.Mutex
	records      []map[string]any
	server       *http.Server
}

func NewRecordingNvidiaProxy(evidencePath, apiKey, model string) *RecordingNvidiaProxy {
	return &RecordingNvidiaProxy{evidencePath: evidencePath, apiKey: apiKey, model: model, upstream: "https://integrate.api.nvidia.com"}
}

func (p *RecordingNvidiaProxy) flush() {
	var builder strings.Builder
	for _, record := range p.records {
		encoded, _ := MarshalSorted(record)
		builder.WriteString(encoded + "\n")
	}
	os.WriteFile(p.evidencePath, []byte(builder.String()), 0o644)
}

func (p *RecordingNvidiaProxy) update(record map[string]any, key string, value any) {
	p.mu.Lock()
	record[key] = value
	p.flush()
	p.mu.Unlock()
}

func (p *RecordingNvidiaProxy) handle(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.NotFound(w, r)
		return
	}
	raw, _ := io.ReadAll(r.Body)
	var body map[string]any
	if json.Unmarshal(raw, &body) != nil || body == nil {
		w.WriteHeader(400)
		return
	}
	messages := listAny(body["messages"])
	serialized, _ := marshalNoEscape(messages)
	contexts := product.Provider.ContextBlock.FindAllString(serialized, -1)
	hashes := []any{}
	for _, item := range contexts {
		sum := sha256.Sum256([]byte(item))
		hashes = append(hashes, hex.EncodeToString(sum[:]))
	}
	latestUser := ""
	toolCount, assistantToolCalls := 0, 0
	toolNames := []any{}
	toolCanary := false
	for _, entry := range messages {
		message, isObject := entry.(map[string]any)
		if !isObject {
			continue
		}
		if message["role"] == "user" {
			latestUser = "None"
			if content, present := message["content"]; present {
				latestUser = stringOf(content)
			} else {
				latestUser = ""
			}
		}
		if message["role"] == "tool" {
			toolCount++
			encoded, _ := marshalNoEscape(message)
			if strings.Contains(encoded, product.Provider.RetentionMarker) {
				toolCanary = true
			}
		}
		for _, call := range listAny(message["tool_calls"]) {
			assistantToolCalls++
			if callObject, ok := call.(map[string]any); ok {
				toolNames = append(toolNames, stringOf(asMap(callObject["function"])["name"]))
			}
		}
	}
	var caseID any
	if match := product.Provider.CaseIDShape.FindString(latestUser); match != "" {
		caseID = match
	}
	record := map[string]any{
		"model": p.model, "status": "sent", "messageCount": len(messages), "toolMessageCount": toolCount,
		"assistantToolCallCount": assistantToolCalls, "toolCallNames": toolNames, "contextHashes": hashes,
		"retentionCanaryPresent": strings.Contains(serialized, product.Provider.RetentionMarker), "toolResultsContainRetentionCanary": toolCanary,
		"latestCaseId": caseID,
	}
	p.mu.Lock()
	p.records = append(p.records, record)
	p.flush()
	p.mu.Unlock()
	path := r.URL.Path
	if !strings.HasPrefix(path, "/v1/") {
		path = "/v1" + path
	}
	outgoing, _ := http.NewRequest("POST", p.upstream+path, bytes.NewReader(raw))
	outgoing.Header.Set("Content-Type", "application/json")
	outgoing.Header.Set("Accept", "text/event-stream")
	outgoing.Header.Set("Authorization", "Bearer "+p.apiKey)
	client := &http.Client{Timeout: 180 * time.Second}
	response, err := client.Do(outgoing)
	if err != nil {
		p.update(record, "status", "upstream-error")
		http.Error(w, "NVIDIA upstream unavailable", 502)
		return
	}
	defer response.Body.Close()
	if response.StatusCode >= 400 {
		p.update(record, "status", response.StatusCode)
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(response.StatusCode)
		w.Write([]byte(`{"error":{"message":"NVIDIA request failed"}}`))
		return
	}
	contentType := response.Header.Get("Content-Type")
	if contentType == "" {
		contentType = "text/event-stream"
	}
	w.Header().Set("Content-Type", contentType)
	w.Header().Set("Cache-Control", "no-cache")
	w.Header().Set("Connection", "close")
	w.WriteHeader(response.StatusCode)
	flusher, _ := w.(http.Flusher)
	reader := bufio.NewReader(response.Body)
	chunk := make([]byte, 4096)
	streamBytes := 0
	for {
		n, readErr := reader.Read(chunk)
		if n > 0 {
			if _, writeErr := w.Write(chunk[:n]); writeErr != nil {
				p.update(record, "clientCancelled", true)
				return
			}
			if flusher != nil {
				flusher.Flush()
			}
			streamBytes += n
			p.mu.Lock()
			record["streamBytes"], record["streamStarted"] = streamBytes, true
			p.flush()
			p.mu.Unlock()
		}
		if readErr != nil {
			return
		}
	}
}

func (p *RecordingNvidiaProxy) Start() (int, error) {
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return 0, err
	}
	p.server = &http.Server{Handler: http.HandlerFunc(p.handle), ReadHeaderTimeout: 30 * time.Second}
	go p.server.Serve(listener)
	p.Port = listener.Addr().(*net.TCPAddr).Port
	return p.Port, nil
}

func (p *RecordingNvidiaProxy) Stop() {
	if p.server != nil {
		p.server.Close()
	}
}

func RecordCount(records []map[string]any, key string, accept func(any) bool) int {
	count := 0
	for _, record := range records {
		if accept(record[key]) {
			count++
		}
	}
	return count
}

func FormatInt(value int64) string {
	return strconv.FormatInt(value, 10)
}

func (p *RecordingNvidiaProxy) SetUpstream(base string) {
	p.upstream = strings.TrimRight(base, "/")
}

func usefulAnswer(lower string) bool {
	for _, group := range product.Provider.UsefulAnswer {
		if !containsAnyOf(lower, group) {
			return false
		}
	}
	return true
}
