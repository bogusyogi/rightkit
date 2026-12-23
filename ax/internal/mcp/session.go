package mcp

import (
	"encoding/json"
	"fmt"
	"math"
	"regexp"
	"strconv"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/ax/internal/redact"
	"github.com/bogusyogi/rightkit/ax/internal/version"
)

// The current revision has no handshake: a client probes with
// `server/discover` and carries its version in every request's `_meta`.
// Servers of the earlier revisions answer `initialize`.
const ModernProtocolVersion = "2026-07-28"

// LegacyProtocolVersions are the handshake-era revisions right-ax accepts.
var LegacyProtocolVersions = []string{"2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"}

const (
	unsupportedProtocolVersion = -32022
	probeTimeout               = 10 * time.Second
	maxListPages               = 200
	defaultTimeout             = 60 * time.Second
)

func clientInfo() map[string]any {
	return map[string]any{"name": "right-ax", "version": version.Version}
}

func modernMeta() map[string]any {
	return map[string]any{
		"io.modelcontextprotocol/protocolVersion":    ModernProtocolVersion,
		"io.modelcontextprotocol/clientInfo":         clientInfo(),
		"io.modelcontextprotocol/clientCapabilities": map[string]any{},
	}
}

// Tool is one entry of tools/list. Raw keeps every field the server sent.
type Tool struct {
	Name         string
	Description  string
	InputSchema  map[string]any
	OutputSchema map[string]any
	Annotations  map[string]any
	Raw          map[string]any
}

// ReadOnly reports whether the server declares the tool free of side effects.
func (t Tool) ReadOnly() bool {
	hint, _ := t.Annotations["readOnlyHint"].(bool)
	return hint
}

// Initialize is the outcome of protocol detection.
type Initialize struct {
	Status          string `json:"status"` // "pass" | "fail"
	Era             string `json:"era"`    // "modern" | "legacy"
	ProtocolVersion string `json:"protocolVersion,omitempty"`
	ServerInfo      any    `json:"serverInfo"`
	Error           any    `json:"error,omitempty"`
}

// ListSummary says whether an optional list method answered.
type ListSummary struct {
	Advertised bool `json:"advertised"`
	Count      int  `json:"count,omitempty"`
	Error      any  `json:"error,omitempty"`
}

// Options describes the server to open. Command is already split into argv.
type Options struct {
	Command                 string
	Args                    []string
	Cwd                     string
	Timeout                 time.Duration
	PassEnv                 []string
	ListResourcesAndPrompts bool
	MaxBufferBytes          int
	MaxUnsolicited          int
	MaxUnsolicitedBytes     int
}

// Session is an opened server with its tool list read to the end.
type Session struct {
	*server
	Tools          []Tool
	ToolsListError any      // nil when every page was read
	ProtocolIssues []string // what a 2026-07-28 tools/list result lacks
	Resources      *ListSummary
	Prompts        *ListSummary
	Initialize     Initialize
}

// Call sends tools/call and returns the whole response message.
func (s *Session) Call(name string, arguments map[string]any) (map[string]any, error) {
	if arguments == nil {
		arguments = map[string]any{}
	}
	return s.request("tools/call", map[string]any{"name": name, "arguments": arguments}, 0)
}

type listing struct {
	items       []any
	err         any
	firstResult map[string]any
}

// listAll reads every page of a list method. A list that cannot be read to
// its end is an error, never a shorter list: a tool on an unread page is an
// uninspected tool. An empty-string cursor is a valid cursor.
func listAll(s *server, method, key string) listing {
	var out listing
	seen := map[string]bool{}
	var cursor *string
	for page := 0; page < maxListPages; page++ {
		params := map[string]any{}
		if cursor != nil {
			params["cursor"] = *cursor
		}
		response, err := s.request(method, params, 0)
		if err != nil {
			out.err = map[string]any{"code": "request_failed", "message": redact.Text(err.Error())}
			return out
		}
		if rpcError, failed := response["error"]; failed && rpcError != nil {
			out.err = rpcError
			return out
		}
		result, _ := response["result"].(map[string]any)
		if result == nil {
			result = map[string]any{}
		}
		if out.firstResult == nil {
			out.firstResult = result
		}
		items, ok := result[key].([]any)
		if !ok {
			out.err = map[string]any{"code": "invalid_list_result", "message": fmt.Sprintf("%s returned no %s array", method, key)}
			return out
		}
		out.items = append(out.items, items...)
		next, present := result["nextCursor"]
		if !present || next == nil {
			return out
		}
		text, isString := next.(string)
		if !isString || seen[text] {
			out.err = map[string]any{"code": "pagination_incomplete", "message": method + " returned an invalid or repeated nextCursor"}
			return out
		}
		seen[text] = true
		cursor = &text
	}
	out.err = map[string]any{"code": "pagination_incomplete", "message": fmt.Sprintf("%s did not end within %d pages", method, maxListPages)}
	return out
}

func stringList(value any) ([]string, bool) {
	items, ok := value.([]any)
	if !ok {
		return nil, false
	}
	out := make([]string, 0, len(items))
	for _, item := range items {
		if text, isString := item.(string); isString {
			out = append(out, text)
		}
	}
	return out, true
}

func contains(list []string, want string) bool {
	for _, item := range list {
		if item == want {
			return true
		}
	}
	return false
}

// connect decides the era as the 2026-07-28 stdio page prescribes: a discover
// result or an UnsupportedProtocolVersionError means a modern server; any
// other answer means a legacy one. A server that stays silent or exits on the
// unknown first message is started again, so `initialize` is the first thing
// it sees.
func connect(options launchOptions) (*server, Initialize, error) {
	s, err := launch(options)
	if err != nil {
		return nil, Initialize{}, err
	}
	probe := options.Timeout
	if probe > probeTimeout {
		probe = probeTimeout
	}
	answer, err := s.request("server/discover", map[string]any{"_meta": modernMeta()}, probe)
	if err != nil {
		s.Close()
		if s, err = launch(options); err != nil {
			return nil, Initialize{}, err
		}
	} else {
		result, _ := answer["result"].(map[string]any)
		rpcError, _ := answer["error"].(map[string]any)
		var supported []string
		isModern := false
		if result != nil {
			supported, isModern = stringList(result["supportedVersions"])
		}
		if !isModern && rpcError != nil {
			if code, _ := rpcError["code"].(float64); code == unsupportedProtocolVersion {
				data, _ := rpcError["data"].(map[string]any)
				supported, isModern = stringList(data["supported"])
			}
		}
		if isModern {
			if result == nil || !contains(supported, ModernProtocolVersion) {
				list := strings.Join(supported, ", ")
				if list == "" {
					list = "no version"
				}
				return s, Initialize{Status: "fail", Era: "modern", Error: map[string]any{"code": "unsupported_protocol_version", "message": fmt.Sprintf("server supports %s; right-ax speaks %s", list, ModernProtocolVersion)}}, nil
			}
			s.useMeta(modernMeta())
			var serverInfo any
			if meta, ok := result["_meta"].(map[string]any); ok {
				serverInfo = meta["io.modelcontextprotocol/serverInfo"]
			}
			return s, Initialize{Status: "pass", Era: "modern", ProtocolVersion: ModernProtocolVersion, ServerInfo: serverInfo}, nil
		}
	}

	answer, err = s.request("initialize", map[string]any{"protocolVersion": LegacyProtocolVersions[0], "capabilities": map[string]any{}, "clientInfo": clientInfo()}, 0)
	if err != nil {
		s.Close()
		return nil, Initialize{}, err
	}
	if rpcError, failed := answer["error"]; failed && rpcError != nil {
		return s, Initialize{Status: "fail", Era: "legacy", Error: rpcError}, nil
	}
	result, _ := answer["result"].(map[string]any)
	negotiated, _ := result["protocolVersion"].(string)
	if !contains(LegacyProtocolVersions, negotiated) {
		return s, Initialize{Status: "fail", Era: "legacy", ProtocolVersion: negotiated, Error: map[string]any{"code": "unsupported_protocol_version", "message": fmt.Sprintf("server negotiated %q", negotiated)}}, nil
	}
	s.notify("notifications/initialized")
	return s, Initialize{Status: "pass", Era: "legacy", ProtocolVersion: negotiated, ServerInfo: result["serverInfo"]}, nil
}

// modernListIssues names the fields 2026-07-28 requires on a tools/list result.
func modernListIssues(result map[string]any) []string {
	issues := []string{}
	if resultType, _ := result["resultType"].(string); resultType != "complete" {
		issues = append(issues, fmt.Sprintf("tools/list resultType is %s, expected \"complete\"", compact(result["resultType"])))
	}
	if ttl, ok := result["ttlMs"].(float64); !ok || math.IsNaN(ttl) || math.IsInf(ttl, 0) {
		issues = append(issues, "tools/list has no numeric ttlMs")
	}
	if scope, _ := result["cacheScope"].(string); scope != "public" && scope != "private" {
		issues = append(issues, fmt.Sprintf("tools/list cacheScope is %s, expected \"public\" or \"private\"", compact(result["cacheScope"])))
	}
	return issues
}

func compact(value any) string {
	if value == nil {
		return "undefined"
	}
	data, err := json.Marshal(value)
	if err != nil {
		return fmt.Sprint(value)
	}
	return string(data)
}

func toTool(item any) (Tool, bool) {
	raw, ok := item.(map[string]any)
	if !ok {
		return Tool{}, false
	}
	name, _ := raw["name"].(string)
	if name == "" {
		return Tool{}, false
	}
	tool := Tool{Name: name, Raw: raw}
	tool.Description, _ = raw["description"].(string)
	tool.InputSchema, _ = raw["inputSchema"].(map[string]any)
	tool.OutputSchema, _ = raw["outputSchema"].(map[string]any)
	tool.Annotations, _ = raw["annotations"].(map[string]any)
	return tool, true
}

// Open starts the server, detects its protocol era and reads its lists.
// An error means the server could not be started or did not answer at all;
// a server that answered with a failure comes back as a Session whose
// Initialize or ToolsListError says so.
func Open(options Options) (*Session, error) {
	if options.Timeout <= 0 {
		options.Timeout = defaultTimeout
	}
	s, initialize, err := connect(launchOptions{
		Command: options.Command, Args: options.Args, Cwd: options.Cwd, Timeout: options.Timeout, PassEnv: options.PassEnv,
		MaxBufferBytes: options.MaxBufferBytes, MaxUnsolicited: options.MaxUnsolicited, MaxUnsolicitedBytes: options.MaxUnsolicitedBytes,
	})
	if err != nil {
		return nil, err
	}
	session := &Session{server: s, Initialize: initialize, Tools: []Tool{}, ProtocolIssues: []string{}}
	if initialize.Status != "pass" {
		session.ToolsListError = initialize.Error
		return session, nil
	}
	listed := listAll(s, "tools/list", "tools")
	session.ToolsListError = listed.err
	for index, item := range listed.items {
		tool, ok := toTool(item)
		if !ok {
			if session.ToolsListError == nil {
				session.ToolsListError = map[string]any{"code": "invalid_tool_entry", "message": fmt.Sprintf("tools/list entry %d is not an object with a name", index)}
			}
			continue
		}
		session.Tools = append(session.Tools, tool)
	}
	if initialize.Era == "modern" && listed.err == nil {
		session.ProtocolIssues = modernListIssues(listed.firstResult)
	}
	if options.ListResourcesAndPrompts {
		summary := func(l listing) *ListSummary {
			if l.err != nil {
				return &ListSummary{Advertised: false, Error: l.err}
			}
			return &ListSummary{Advertised: true, Count: len(l.items)}
		}
		session.Resources = summary(listAll(s, "resources/list", "resources"))
		session.Prompts = summary(listAll(s, "prompts/list", "prompts"))
	}
	return session, nil
}

// StackHit is one line of a raw stack trace or panic found in output.
type StackHit struct {
	Line int    `json:"line"`
	Text string `json:"text"`
}

var (
	jsFrame       = regexp.MustCompile(`^\s*at\s+`)
	jsErrorHead   = regexp.MustCompile(`^\s*(?:Error|TypeError|ReferenceError|RangeError|SyntaxError):`)
	nodeInternal  = regexp.MustCompile(`^\s*node:internal/`)
	goPanic       = regexp.MustCompile(`^(?:panic: |goroutine \d+ \[[^\]]+\]:)`)
	pythonTrace   = regexp.MustCompile(`^Traceback \(most recent call last\):`)
	rustPanic     = regexp.MustCompile(`^thread '.*' panicked at |^stack backtrace:`)
	sdkValidation = regexp.MustCompile(`^Input validation error: Invalid arguments for tool [A-Za-z0-9_.-]+:`)
	lineBreak     = regexp.MustCompile(`\r?\n`)
)

// FindStackTraces finds raw stack traces (JavaScript, Go, Python, Rust) in text.
func FindStackTraces(text string) []StackHit {
	hits := []StackHit{}
	lines := lineBreak.Split(text, -1)
	for index, line := range lines {
		next := ""
		if index+1 < len(lines) {
			next = lines[index+1]
		}
		switch {
		case jsFrame.MatchString(line),
			jsErrorHead.MatchString(line) && jsFrame.MatchString(next),
			nodeInternal.MatchString(line),
			goPanic.MatchString(line),
			pythonTrace.MatchString(line),
			rustPanic.MatchString(line):
			hits = append(hits, StackHit{Line: index + 1, Text: truncate(strings.TrimSpace(line), 200)})
		}
	}
	return hits
}

// Classification is what one tools/call response amounts to. Every string
// taken from the server's own output is redacted before it is kept.
type Classification struct {
	Kind              string // jsonrpc-error | stack-trace | input-required | typed-error | untyped-error | success
	Code              string
	Message           string
	Stack             []StackHit
	ContractGaps      []string // what a typed error lacks of {code, retryable, remediation}
	Sample            string
	StructuredContent any
}

func formatCode(value any) string {
	switch code := value.(type) {
	case nil:
		return "unknown"
	case float64:
		return strconv.FormatFloat(code, 'f', -1, 64)
	case string:
		return code
	}
	return fmt.Sprint(value)
}

// Classify reads one tools/call response message.
func Classify(message map[string]any) Classification {
	if rpcError, ok := message["error"].(map[string]any); ok {
		text, _ := rpcError["message"].(string)
		return Classification{Kind: "jsonrpc-error", Code: formatCode(rpcError["code"]), Message: redact.Text(text)}
	}
	result, _ := message["result"].(map[string]any)
	var texts []string
	if content, ok := result["content"].([]any); ok {
		for _, part := range content {
			block, _ := part.(map[string]any)
			if kind, _ := block["type"].(string); kind == "text" {
				text, _ := block["text"].(string)
				texts = append(texts, text)
			}
		}
	}
	joined := strings.Join(texts, "\n")
	if stack := FindStackTraces(joined); len(stack) > 0 {
		for index := range stack {
			stack[index].Text = redact.Text(stack[index].Text)
		}
		return Classification{Kind: "stack-trace", Stack: stack}
	}
	if resultType, _ := result["resultType"].(string); resultType == "input_required" {
		return Classification{Kind: "input-required"}
	}
	if isError, _ := result["isError"].(bool); isError {
		// The envelope may sit in structuredContent (MCP-native) or as JSON in
		// a text block. ContractGaps names what it lacks of the typed-error
		// contract; a code alone does not tell an agent whether to retry.
		var envelopes []any
		if structured, ok := result["structuredContent"].(map[string]any); ok {
			envelopes = append(envelopes, structured["error"])
		}
		for _, text := range texts {
			var parsed any
			if json.Unmarshal([]byte(text), &parsed) == nil {
				if object, ok := parsed.(map[string]any); ok {
					envelopes = append(envelopes, object["error"])
				}
			}
		}
		for _, envelope := range envelopes {
			typed, ok := envelope.(map[string]any)
			if !ok {
				continue
			}
			code, hasCode := typed["code"]
			if !hasCode || code == nil {
				continue
			}
			gaps := []string{}
			if text, isString := code.(string); !isString || strings.TrimSpace(text) == "" {
				gaps = append(gaps, "code is not a non-empty string")
			}
			if _, isBool := typed["retryable"].(bool); !isBool {
				gaps = append(gaps, "retryable is not a boolean")
			}
			remediation, present := typed["remediation"]
			if text, isString := remediation.(string); !(present && remediation == nil) && (!isString || strings.TrimSpace(text) == "") {
				gaps = append(gaps, "remediation is missing")
			}
			text, _ := typed["message"].(string)
			sample, _ := json.Marshal(map[string]any{"error": typed})
			return Classification{Kind: "typed-error", Code: formatCode(code), ContractGaps: gaps, Message: redact.Text(text), Sample: redact.Text(truncate(string(sample), 400))}
		}
		for _, text := range texts {
			if sdkValidation.MatchString(text) {
				// The MCP SDK's own argument check: a stable, recognisable rejection.
				return Classification{Kind: "typed-error", Code: "invalid_arguments", ContractGaps: []string{}, Message: redact.Text(text), Sample: redact.Text(truncate(text, 400))}
			}
		}
		return Classification{Kind: "untyped-error", Sample: redact.Text(truncate(joined, 500))}
	}
	return Classification{Kind: "success", StructuredContent: result["structuredContent"], Sample: redact.Text(truncate(joined, 300))}
}
