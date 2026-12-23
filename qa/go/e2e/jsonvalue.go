package e2e

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"strconv"
	"strings"
)

func DecodeJSON(text string) (any, error) {
	decoder := json.NewDecoder(strings.NewReader(text))
	decoder.UseNumber()
	var value any
	if err := decoder.Decode(&value); err != nil {
		return nil, err
	}
	if _, err := decoder.Token(); err != io.EOF {
		if err == nil {
			return nil, errors.New("trailing characters")
		}
		return nil, err
	}
	return value, nil
}

func LastJSONLine(text string) any {
	lines := RustLines(text)
	for i := len(lines) - 1; i >= 0; i-- {
		if strings.HasPrefix(lines[i], "{") {
			value, err := DecodeJSON(lines[i])
			if err != nil {
				return nil
			}
			return value
		}
	}
	return nil
}

func JSONAt(v any, path ...any) any {
	for _, step := range path {
		switch key := step.(type) {
		case string:
			object, ok := v.(map[string]any)
			if !ok {
				return nil
			}
			v = object[key]
		case int:
			array, ok := v.([]any)
			if !ok || key < 0 || key >= len(array) {
				return nil
			}
			v = array[key]
		default:
			return nil
		}
	}
	return v
}

func JSONU64(v any) (uint64, bool) {
	if n, ok := v.(json.Number); ok {
		u, err := strconv.ParseUint(n.String(), 10, 64)
		return u, err == nil
	}
	return 0, false
}

func JSONI64(v any) (int64, bool) {
	if n, ok := v.(json.Number); ok {
		i, err := strconv.ParseInt(n.String(), 10, 64)
		return i, err == nil
	}
	return 0, false
}

func JSONF64(v any) (float64, bool) {
	if n, ok := v.(json.Number); ok {
		f, err := n.Float64()
		return f, err == nil
	}
	return 0, false
}

func JSONStr(v any) (string, bool) {
	s, ok := v.(string)
	return s, ok
}

func JSONBool(v any) (bool, bool) {
	b, ok := v.(bool)
	return b, ok
}

func JSONArray(v any) ([]any, bool) {
	a, ok := v.([]any)
	return a, ok
}

func JSONObject(v any) (map[string]any, bool) {
	o, ok := v.(map[string]any)
	return o, ok
}

func JSONIsNull(v any) bool { return v == nil }

func JSONText(v any) string {
	return jsonEncode(v, "")
}

func JSONPretty(v any) string {
	return jsonEncode(v, "  ")
}

func jsonEncode(v any, indent string) string {
	var buf bytes.Buffer
	encoder := json.NewEncoder(&buf)
	encoder.SetEscapeHTML(false)
	if indent != "" {
		encoder.SetIndent("", indent)
	}
	if err := encoder.Encode(v); err != nil {
		return fmt.Sprintf("<unencodable JSON: %v>", err)
	}
	return strings.TrimSuffix(buf.String(), "\n")
}
