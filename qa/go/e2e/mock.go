package e2e

import (
	"bufio"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"reflect"
	"strings"
	"sync"
	"testing"
	"time"
)

func PostOnly(handler func(w http.ResponseWriter, r *http.Request)) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodPost {
			http.Error(w, "Unsupported method ("+r.Method+")", http.StatusNotImplemented)
			return
		}
		handler(w, r)
	})
}

func ReadBody(r *http.Request) []byte {
	raw, _ := io.ReadAll(r.Body)
	return raw
}

func ParseObject(raw []byte) map[string]any {
	var value map[string]any
	if json.Unmarshal(raw, &value) != nil || value == nil {
		return map[string]any{}
	}
	return value
}

func ParseJSON(raw []byte) (any, bool) {
	var value any
	if json.Unmarshal(raw, &value) != nil {
		return nil, false
	}
	return value, true
}

func ArgumentsText(args any) string {
	switch x := args.(type) {
	case string:
		return x
	case json.RawMessage:
		return string(x)
	case []byte:
		return string(x)
	}
	return PyDumps(args)
}

func RandomHex(n int) string {
	buf := make([]byte, n)
	rand.Read(buf)
	return hex.EncodeToString(buf)
}

type SSE struct {
	w http.ResponseWriter
	f http.Flusher
}

func StartSSE(w http.ResponseWriter) *SSE {
	w.Header().Set("content-type", "text/event-stream")
	w.WriteHeader(http.StatusOK)
	f, _ := w.(http.Flusher)
	if f != nil {
		f.Flush()
	}
	return &SSE{w: w, f: f}
}

func (s *SSE) Send(data any) {
	text, ok := data.(string)
	if !ok {
		text = PyDumps(data)
	}
	fmt.Fprintf(s.w, "data: %s\n\n", text)
	s.flush()
}

func (s *SSE) Raw(text string) {
	io.WriteString(s.w, text)
	s.flush()
}

func (s *SSE) flush() {
	if s.f != nil {
		s.f.Flush()
	}
}

func AbortConnection(w http.ResponseWriter) {
	if hijacker, ok := w.(http.Hijacker); ok {
		if conn, _, err := hijacker.Hijack(); err == nil {
			if tcp, ok := conn.(*net.TCPConn); ok {
				tcp.SetLinger(0)
			}
			conn.Close()
		}
	}
}

func WriteJSONBody(w http.ResponseWriter, status int, body []byte, headers map[string]string) {
	w.Header().Set("content-type", "application/json")
	for k, v := range headers {
		w.Header().Set(k, v)
	}
	w.Header().Set("content-length", fmt.Sprint(len(body)))
	w.WriteHeader(status)
	w.Write(body)
}

func ChunkOf(base map[string]any, delta map[string]any, finish any, usage any) map[string]any {
	out := map[string]any{}
	for k, v := range base {
		out[k] = v
	}
	out["choices"] = []any{map[string]any{"index": 0, "delta": delta, "finish_reason": finish}}
	if usage != nil {
		out["usage"] = usage
	}
	return out
}

func ChatBase(id, model string) map[string]any {
	return map[string]any{"id": id, "object": "chat.completion.chunk", "model": model}
}

func ToolCallDelta(index int, id, name string, args any) map[string]any {
	return map[string]any{"tool_calls": []any{map[string]any{
		"index": index, "id": id, "type": "function",
		"function": map[string]any{"name": name, "arguments": ArgumentsText(args)}}}}
}

func WholeMessage(id, model string, message map[string]any, finish string, usage any) map[string]any {
	return map[string]any{"id": id, "object": "chat.completion", "model": model, "usage": usage,
		"choices": []any{map[string]any{"index": 0, "message": message, "finish_reason": finish}}}
}

type Lines struct {
	mu    sync.Mutex
	items []string
}

func (l *Lines) Add(line string) {
	l.mu.Lock()
	l.items = append(l.items, line)
	l.mu.Unlock()
}

func (l *Lines) Snapshot() []string {
	l.mu.Lock()
	defer l.mu.Unlock()
	return append([]string(nil), l.items...)
}

func (l *Lines) Len() int {
	l.mu.Lock()
	defer l.mu.Unlock()
	return len(l.items)
}

func (l *Lines) Since(start int) []string {
	l.mu.Lock()
	defer l.mu.Unlock()
	if start > len(l.items) {
		start = len(l.items)
	}
	return append([]string(nil), l.items[start:]...)
}

func (l *Lines) Join(start int) string {
	return strings.Join(l.Since(start), "")
}

type Stream struct {
	Lines *Lines
	body  io.Closer
}

func (s *Stream) Close() {
	if s.body != nil {
		s.body.Close()
	}
}

func OpenStreamAfter(t testing.TB, sb *Sandbox, session string, after int64, settle time.Duration) *Stream {
	t.Helper()
	url := fmt.Sprintf("http://127.0.0.1:%d/sessions/%s/events", sb.Port, session)
	if after >= 0 {
		url = fmt.Sprintf("%s?after=%d", url, after)
	}
	request, err := http.NewRequest("GET", url, nil)
	if err != nil {
		t.Fatalf("event stream request: %v", err)
	}
	request.Header.Set("Authorization", "Bearer "+sb.Token)
	request.Header.Set("Accept", "text/event-stream")
	response, err := (&http.Client{}).Do(request)
	if err != nil {
		t.Fatalf("event stream of %s: %v", session, err)
	}
	if response.StatusCode >= 400 {
		response.Body.Close()
		t.Fatalf("event stream of %s: HTTP %d", session, response.StatusCode)
	}
	stream := &Stream{Lines: &Lines{}, body: response.Body}
	t.Cleanup(stream.Close)
	go func() {
		reader := bufio.NewReader(response.Body)
		for {
			line, err := reader.ReadString('\n')
			if line != "" {
				stream.Lines.Add(line)
			}
			if err != nil {
				return
			}
		}
	}()
	time.Sleep(settle)
	return stream
}

func JSONLines(text string) []map[string]any {
	var rows []map[string]any
	for _, line := range strings.Split(text, "\n") {
		line = strings.TrimSpace(line)
		if !strings.HasPrefix(line, "{") {
			continue
		}
		var value any
		if json.Unmarshal([]byte(line), &value) != nil {
			continue
		}
		if m, ok := value.(map[string]any); ok {
			rows = append(rows, m)
		}
	}
	return rows
}

func DataEvent(line string) map[string]any {
	if !strings.HasPrefix(line, "data:") {
		return nil
	}
	var value any
	if json.Unmarshal([]byte(line[5:]), &value) != nil {
		return nil
	}
	m, _ := value.(map[string]any)
	return m
}

func QuoteAll(s string) string {
	var out strings.Builder
	for _, b := range []byte(s) {
		switch {
		case b >= 'a' && b <= 'z', b >= 'A' && b <= 'Z', b >= '0' && b <= '9', b == '_', b == '.', b == '-', b == '~':
			out.WriteByte(b)
		default:
			fmt.Fprintf(&out, "%%%02X", b)
		}
	}
	return out.String()
}

func AsMap(v any) map[string]any {
	m, _ := v.(map[string]any)
	return m
}

func AsList(v any) []any {
	l, _ := v.([]any)
	return l
}

func AsString(v any) string {
	s, _ := v.(string)
	return s
}

func Truthy(v any) bool {
	switch x := v.(type) {
	case nil:
		return false
	case bool:
		return x
	case string:
		return x != ""
	case float64:
		return x != 0
	case int:
		return x != 0
	case []any:
		return len(x) > 0
	case map[string]any:
		return len(x) > 0
	}
	value := reflect.ValueOf(v)
	switch value.Kind() {
	case reflect.Slice, reflect.Map, reflect.Array, reflect.String:
		return value.Len() > 0
	case reflect.Ptr, reflect.Interface, reflect.Func, reflect.Chan:
		return !value.IsNil()
	}
	return !value.IsZero()
}

func ToInt(v any) int {
	switch x := v.(type) {
	case float64:
		return int(x)
	case int:
		return x
	case int64:
		return int(x)
	case json.Number:
		n, _ := x.Int64()
		return int(n)
	}
	return 0
}
