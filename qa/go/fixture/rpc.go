package fixture

import (
	"bufio"
	"bytes"
	"encoding/json"
	"io"
	"os"
	"strconv"
	"strings"
)

type LineRPC struct {
	in  *bufio.Reader
	out *bufio.Writer
}

func NewLineRPC() *LineRPC {
	return &LineRPC{in: bufio.NewReaderSize(os.Stdin, 1<<20), out: bufio.NewWriter(os.Stdout)}
}

func (r *LineRPC) Read() (map[string]any, bool) {
	line, err := r.in.ReadString('\n')
	if line == "" && err != nil {
		return nil, false
	}
	var message map[string]any
	if json.Unmarshal([]byte(line), &message) != nil || message == nil {
		message = map[string]any{}
	}
	return message, true
}

func (r *LineRPC) Send(value map[string]any) {
	r.out.Write(Encode(value))
	r.out.WriteByte('\n')
	r.out.Flush()
}

func Encode(value any) []byte {
	var buffer bytes.Buffer
	encoder := json.NewEncoder(&buffer)
	encoder.SetEscapeHTML(false)
	encoder.Encode(value)
	return bytes.TrimRight(buffer.Bytes(), "\n")
}

type object = map[string]any

func AppendLine(path, line string) {
	handle, err := os.OpenFile(path, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o644)
	if err != nil {
		return
	}
	handle.WriteString(line)
	handle.Close()
}

func VersionOf(message map[string]any) string {
	if params, ok := message["params"].(map[string]any); ok {
		if requested, ok := params["protocolVersion"].(string); ok && requested != "" {
			return requested
		}
	}
	return "2025-06-18"
}

func ParamsOf(message map[string]any) map[string]any {
	params, _ := message["params"].(map[string]any)
	if params == nil {
		params = map[string]any{}
	}
	return params
}

func MethodError(rid any) map[string]any {
	return object{"jsonrpc": "2.0", "id": rid, "error": object{"code": -32601, "message": "method not found"}}
}

func IDMethod(message map[string]any) (any, string, bool) {
	rid, hasID := message["id"]
	method, hasMethod := message["method"].(string)
	return rid, method, hasID && hasMethod && rid != nil
}

type FrameRPC struct {
	in  *bufio.Reader
	out *bufio.Writer
}

func NewFrameRPC() *FrameRPC {
	return &FrameRPC{in: bufio.NewReaderSize(os.Stdin, 1<<20), out: bufio.NewWriter(os.Stdout)}
}

func (r *FrameRPC) Read() map[string]any {
	length := -1
	for {
		line, err := r.in.ReadString('\n')
		if err != nil && line == "" {
			return nil
		}
		line = strings.TrimSpace(line)
		if line == "" {
			break
		}
		key, value, _ := strings.Cut(line, ":")
		if strings.ToLower(strings.TrimSpace(key)) == "content-length" {
			length, _ = strconv.Atoi(strings.TrimSpace(value))
		}
	}
	if length < 0 {
		return nil
	}
	body := make([]byte, length)
	if _, err := io.ReadFull(r.in, body); err != nil {
		return nil
	}
	var message map[string]any
	json.Unmarshal(body, &message)
	if message == nil {
		message = map[string]any{}
	}
	return message
}

func (r *FrameRPC) Send(value map[string]any) {
	body := Encode(value)
	r.out.WriteString("Content-Length: " + strconv.Itoa(len(body)) + "\r\n\r\n")
	r.out.Write(body)
	r.out.Flush()
}
