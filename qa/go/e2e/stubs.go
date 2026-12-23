package e2e

import (
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"runtime"
	"strings"
	"sync"
	"testing"
	"time"
)

type ToolCall struct {
	Name string
	Args any
	Text string
}

type stubHold struct {
	match func(string) bool
	gate  chan struct{}
}

type ToolCallStub struct {
	URL          string
	FinalText    string
	server       *http.Server
	mu           sync.Mutex
	calls        []ToolCall
	bodies       []string
	toolRequests int
	holds        []stubHold
}

func NewToolCallStub(t testing.TB, calls []ToolCall) *ToolCallStub {
	t.Helper()
	stub := &ToolCallStub{calls: calls, FinalText: "stub-done"}
	stub.URL = serve(t, http.HandlerFunc(stub.handle), &stub.server)
	return stub
}

func (s *ToolCallStub) Bodies() []string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return append([]string(nil), s.bodies...)
}

func (s *ToolCallStub) LastBody() string {
	bodies := s.Bodies()
	if len(bodies) == 0 {
		return ""
	}
	return bodies[len(bodies)-1]
}

func (s *ToolCallStub) LastToolsBody() string {
	bodies := s.Bodies()
	for i := len(bodies) - 1; i >= 0; i-- {
		if strings.Contains(bodies[i], `"tools"`) {
			return bodies[i]
		}
	}
	return ""
}

func (s *ToolCallStub) Add(calls ...ToolCall) {
	s.mu.Lock()
	s.calls = append(s.calls, calls...)
	s.mu.Unlock()
}

func (s *ToolCallStub) Replace(calls []ToolCall) {
	s.mu.Lock()
	s.calls = append([]ToolCall(nil), calls...)
	s.toolRequests = 0
	s.mu.Unlock()
}

func (s *ToolCallStub) ToolRequests() int {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.toolRequests
}

func (s *ToolCallStub) Close() {
	s.server.Close()
}

func (s *ToolCallStub) Hold(match func(body string) bool) func() {
	s.mu.Lock()
	defer s.mu.Unlock()
	gate := make(chan struct{})
	s.holds = append(s.holds, stubHold{match: match, gate: gate})
	var once sync.Once
	return func() { once.Do(func() { close(gate) }) }
}

func (s *ToolCallStub) wait(r *http.Request, raw []byte) {
	s.mu.Lock()
	var gates []chan struct{}
	for _, hold := range s.holds {
		if hold.match(string(raw)) {
			gates = append(gates, hold.gate)
		}
	}
	s.mu.Unlock()
	for _, gate := range gates {
		select {
		case <-gate:
		case <-r.Context().Done():
			return
		}
	}
}

func (s *ToolCallStub) handle(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.NotFound(w, r)
		return
	}
	raw, _ := io.ReadAll(r.Body)
	var request map[string]any
	json.Unmarshal(raw, &request)
	s.mu.Lock()
	s.bodies = append(s.bodies, string(raw))
	var call *ToolCall
	finalOverride := ""
	if tools, ok := request["tools"].([]any); ok && len(tools) > 0 && s.toolRequests < len(s.calls) {
		step := s.calls[s.toolRequests]
		s.toolRequests++
		if step.Name != "" {
			call = &step
		} else if step.Text != "" {
			finalOverride = step.Text
		}
	}
	index := s.toolRequests
	final := s.FinalText
	if finalOverride != "" {
		final = finalOverride
	}
	s.mu.Unlock()
	s.wait(r, raw)
	usage := map[string]any{"prompt_tokens": 10, "completion_tokens": 3, "total_tokens": 13}
	var arguments string
	if call != nil {
		encoded, _ := json.Marshal(call.Args)
		arguments = string(encoded)
	}
	if stream, _ := request["stream"].(bool); !stream {
		message := map[string]any{"role": "assistant", "content": final}
		finish := "stop"
		if call != nil {
			message = map[string]any{"role": "assistant", "content": nil, "tool_calls": []any{map[string]any{
				"id": fmt.Sprintf("call_%d", index), "type": "function",
				"function": map[string]any{"name": call.Name, "arguments": arguments}}}}
			finish = "tool_calls"
		}
		writeJSON(w, 200, map[string]any{"id": "chatcmpl-stub", "object": "chat.completion", "model": product.Model,
			"choices": []any{map[string]any{"index": 0, "message": message, "finish_reason": finish}}, "usage": usage})
		return
	}
	sse := startSSE(w)
	base := func(choice map[string]any, extra map[string]any) map[string]any {
		chunk := map[string]any{"id": "chatcmpl-stub", "object": "chat.completion.chunk", "model": product.Model, "choices": []any{choice}}
		for k, v := range extra {
			chunk[k] = v
		}
		return chunk
	}
	if call != nil {
		sse.send(base(map[string]any{"index": 0, "delta": map[string]any{"role": "assistant", "content": ""}, "finish_reason": nil}, nil))
		sse.send(base(map[string]any{"index": 0, "delta": map[string]any{"tool_calls": []any{map[string]any{
			"index": 0, "id": fmt.Sprintf("call_%d", index), "type": "function",
			"function": map[string]any{"name": call.Name, "arguments": arguments}}}}, "finish_reason": nil}, nil))
		sse.send(base(map[string]any{"index": 0, "delta": map[string]any{}, "finish_reason": "tool_calls"}, map[string]any{"usage": usage}))
	} else {
		sse.send(base(map[string]any{"index": 0, "delta": map[string]any{"role": "assistant", "content": final}, "finish_reason": nil}, nil))
		sse.send(base(map[string]any{"index": 0, "delta": map[string]any{}, "finish_reason": "stop"}, map[string]any{"usage": usage}))
	}
	sse.send("[DONE]")
}

type ProviderStub struct {
	URL        string
	server     *http.Server
	mu         sync.Mutex
	script     []string
	byModel    map[string]string
	requests   int
	modelsSeen []string
	bodies     []string
	Answer     string
}

func NewProviderStub(t testing.TB, script []string, byModel map[string]string) *ProviderStub {
	t.Helper()
	stub := &ProviderStub{script: script, byModel: byModel, Answer: "stub-answer"}
	stub.URL = serve(t, http.HandlerFunc(stub.handle), &stub.server)
	return stub
}

func (s *ProviderStub) Requests() int {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.requests
}

func (s *ProviderStub) ModelsSeen() []string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return append([]string(nil), s.modelsSeen...)
}

func (s *ProviderStub) Bodies() []string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return append([]string(nil), s.bodies...)
}

func (s *ProviderStub) Close() {
	s.server.Close()
}

var stubErrorKinds = map[string]string{"429": "rate_limit_error", "529": "overloaded_error", "500": "api_error",
	"400": "invalid_request_error", "401": "authentication_error", "403": "permission_error"}

func (s *ProviderStub) handle(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.NotFound(w, r)
		return
	}
	raw, _ := io.ReadAll(r.Body)
	s.mu.Lock()
	index := min(s.requests, len(s.script)-1)
	s.requests++
	action := "ok"
	if index >= 0 {
		action = s.script[index]
	}
	s.bodies = append(s.bodies, string(raw))
	if len(s.byModel) > 0 {
		var request struct {
			Model string `json:"model"`
		}
		json.Unmarshal(raw, &request)
		s.modelsSeen = append(s.modelsSeen, request.Model)
		model := request.Model
		if i := strings.LastIndex(model, "::"); i >= 0 {
			model = model[i+2:]
		}
		if i := strings.LastIndex(model, "/"); i >= 0 {
			model = model[i+1:]
		}
		action = "ok"
		if chosen, ok := s.byModel[model]; ok {
			action = chosen
		}
	}
	answer := s.Answer
	s.mu.Unlock()
	if kind, ok := stubErrorKinds[action]; ok {
		if action == "429" {
			w.Header().Set("retry-after", "1")
		}
		var status int
		fmt.Sscan(action, &status)
		writeJSON(w, status, map[string]any{"type": "error", "error": map[string]any{"type": kind, "message": "stub " + action}})
		return
	}
	sse := startSSE(w)
	base := map[string]any{"id": "chatcmpl-stub", "object": "chat.completion.chunk", "model": product.Model}
	chunk := func(delta map[string]any, finish any, usage bool) map[string]any {
		out := map[string]any{}
		for k, v := range base {
			out[k] = v
		}
		out["choices"] = []any{map[string]any{"index": 0, "delta": delta, "finish_reason": finish}}
		if usage {
			out["usage"] = map[string]any{"prompt_tokens": 10, "completion_tokens": 3, "total_tokens": 13}
		}
		return out
	}
	sse.send(chunk(map[string]any{"role": "assistant", "content": ""}, nil, false))
	if action == "cut" {
		sse.send(chunk(map[string]any{"content": "par"}, nil, false))
		if hijacker, ok := w.(http.Hijacker); ok {
			if conn, _, err := hijacker.Hijack(); err == nil {
				if tcp, ok := conn.(*net.TCPConn); ok {
					tcp.SetLinger(0)
				}
				conn.Close()
			}
		}
		return
	}
	sse.send(chunk(map[string]any{"content": answer}, nil, false))
	sse.send(chunk(map[string]any{}, "stop", true))
	sse.send("[DONE]")
}

type sseWriter struct {
	w http.ResponseWriter
	f http.Flusher
}

func startSSE(w http.ResponseWriter) *sseWriter {
	w.Header().Set("content-type", "text/event-stream")
	w.WriteHeader(200)
	flusher, _ := w.(http.Flusher)
	return &sseWriter{w: w, f: flusher}
}

func (s *sseWriter) send(data any) {
	text, ok := data.(string)
	if !ok {
		encoded, _ := json.Marshal(data)
		text = string(encoded)
	}
	fmt.Fprintf(s.w, "data: %s\n\n", text)
	if s.f != nil {
		s.f.Flush()
	}
}

func writeJSON(w http.ResponseWriter, status int, value any) {
	body, _ := json.Marshal(value)
	w.Header().Set("content-type", "application/json")
	w.Header().Set("content-length", fmt.Sprint(len(body)))
	w.WriteHeader(status)
	w.Write(body)
}

func serve(t testing.TB, handler http.Handler, server **http.Server) string {
	t.Helper()
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("stub listener: %v", err)
	}
	*server = &http.Server{Handler: handler, ReadHeaderTimeout: 30 * time.Second}
	go (*server).Serve(listener)
	t.Cleanup(func() { (*server).Close() })
	return fmt.Sprintf("http://%s/v1", listener.Addr().String())
}

func Serve(t testing.TB, handler http.Handler) string {
	t.Helper()
	var server *http.Server
	url := serve(t, handler, &server)
	return strings.TrimSuffix(url, "/v1")
}

func (s *Sandbox) BadProviderSandbox(baseURL, key string) []string {
	route := strings.Replace(product.RouteTOML(), product.RouteBaseURL, baseURL, 1)
	if runtime.GOOS != "linux" {
		route = strings.Replace(route, "api-key-required = true", "api-key-required = false", 1)
	}
	s.WriteFile(product.RouteFile, route)
	s.Env[product.KeyVariable] = key
	return []string{"--auto", "--trust-workspace", "--model", product.ModelRoute()}
}

func (s *Sandbox) RunToolCalls(calls []ToolCall, modeArgs []string, timeout time.Duration) (*ToolCallStub, Result) {
	s.T.Helper()
	stub := NewToolCallStub(s.T, calls)
	defer stub.Close()
	s.BadProviderSandbox(stub.URL, "stub-key-not-real")
	if timeout == 0 {
		timeout = 180 * time.Second
	}
	args := append(append([]string{"run"}, modeArgs...), "--model", product.ModelRoute(), "Do the scripted steps.")
	return stub, s.CLIWith(CLIOptions{Timeout: timeout}, args...)
}

func (s *Sandbox) StubConfig(url string) {
	toml := strings.Replace(product.RouteTOML(), product.RouteBaseURL, url, 1)
	toml = strings.ReplaceAll(toml, product.Model, product.StubModel)
	toml += "\n[model]\ndefault-model = \"" + product.StubModel + "\"\n"
	s.WriteFile(product.RouteFile, toml)
	s.Env[product.KeyVariable] = "stub-key-not-real"
}

func DaemonDB(t testing.TB, info DaemonInfo) string {
	t.Helper()
	data, err := os.ReadFile(info.Out)
	if err != nil {
		t.Fatalf("daemon record: %v", err)
	}
	line, _, _ := strings.Cut(string(data), "\n")
	var record struct {
		DatabasePath string `json:"DatabasePath"`
	}
	json.Unmarshal([]byte(line), &record)
	return record.DatabasePath
}

func (s *Sandbox) Turn(session, prompt string, timeout time.Duration) string {
	s.T.Helper()
	if prompt == "" {
		prompt = "Reply with exactly: hi"
	}
	if timeout == 0 {
		timeout = 120 * time.Second
	}
	result := s.CLIWith(CLIOptions{Timeout: timeout}, "run", "--auto", "--trust-workspace", "--session-id", session, prompt)
	Expect(s.T, result.Code == 0, "turn on %s failed (%d): %q", session, result.Code, Tail(result.Combined(), 300))
	return result.Out
}

func ToolResultsInOrder(body string) []string {
	var request struct {
		Messages []struct {
			Role    string          `json:"role"`
			Content json.RawMessage `json:"content"`
		} `json:"messages"`
	}
	if json.Unmarshal([]byte(body), &request) != nil {
		return nil
	}
	var out []string
	for _, message := range request.Messages {
		if message.Role == "tool" {
			out = append(out, string(message.Content))
		}
	}
	return out
}
