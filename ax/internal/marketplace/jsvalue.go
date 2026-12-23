package marketplace

// The source list is read and the manifests are written the way Node does it:
// object keys keep their input order, findings quote input values as
// JSON.stringify would, and nothing beyond JSON's own minimum is escaped.
// encoding/json does none of the three (it sorts map keys and always escapes
// U+2028 and U+2029), and the generated manifests are compared byte for byte.

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"strconv"
	"strings"
	"unicode/utf16"
)

// object is a JSON object that remembers the order of its keys.
type object struct {
	keys   []string
	values map[string]any
}

func newObject() *object {
	return &object{values: map[string]any{}}
}

// set keeps the first position of a repeated key and its last value, as
// JSON.parse does.
func (o *object) set(key string, value any) *object {
	if _, seen := o.values[key]; !seen {
		o.keys = append(o.keys, key)
	}
	o.values[key] = value
	return o
}

// get reports whether the key is present; a present null is (nil, true), which
// is how JavaScript's null differs from undefined.
func (o *object) get(key string) (any, bool) {
	value, ok := o.values[key]
	return value, ok
}

// text returns the string at key, or "" when it is absent or not a string.
func (o *object) text(key string) string {
	value, _ := o.values[key].(string)
	return value
}

func decodeOrdered(data []byte) (any, error) {
	// Unmarshal into a RawMessage checks the whole document's syntax without
	// converting any number.
	var raw json.RawMessage
	if err := json.Unmarshal(data, &raw); err != nil {
		return nil, err
	}
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.UseNumber()
	return decodeValue(decoder)
}

func decodeValue(decoder *json.Decoder) (any, error) {
	token, err := decoder.Token()
	if err != nil {
		return nil, err
	}
	delim, isDelim := token.(json.Delim)
	if !isDelim {
		return token, nil
	}
	switch delim {
	case '{':
		out := newObject()
		for decoder.More() {
			keyToken, err := decoder.Token()
			if err != nil {
				return nil, err
			}
			key, ok := keyToken.(string)
			if !ok {
				return nil, errors.New("object key is not a string")
			}
			value, err := decodeValue(decoder)
			if err != nil {
				return nil, err
			}
			out.set(key, value)
		}
		if _, err := decoder.Token(); err != nil {
			return nil, err
		}
		return out, nil
	case '[':
		out := []any{}
		for decoder.More() {
			value, err := decodeValue(decoder)
			if err != nil {
				return nil, err
			}
			out = append(out, value)
		}
		if _, err := decoder.Token(); err != nil {
			return nil, err
		}
		return out, nil
	}
	return nil, fmt.Errorf("unexpected %v", delim)
}

// truthy is JavaScript's truthiness for a decoded JSON value.
func truthy(value any) bool {
	switch typed := value.(type) {
	case nil:
		return false
	case bool:
		return typed
	case string:
		return typed != ""
	case json.Number:
		number, _ := strconv.ParseFloat(typed.String(), 64)
		return number != 0
	}
	return true
}

// jsType is JavaScript's typeof; present is false for undefined.
func jsType(value any, present bool) string {
	if !present {
		return "undefined"
	}
	switch value.(type) {
	case bool:
		return "boolean"
	case string:
		return "string"
	case json.Number:
		return "number"
	}
	return "object"
}

// jsString is JavaScript's String(value).
func jsString(value any, present bool) string {
	if !present {
		return "undefined"
	}
	switch typed := value.(type) {
	case nil:
		return "null"
	case bool:
		return strconv.FormatBool(typed)
	case string:
		return typed
	case json.Number:
		return jsNumber(typed)
	case []any:
		parts := make([]string, len(typed))
		for i, item := range typed {
			if item != nil {
				parts[i] = jsString(item, true)
			}
		}
		return strings.Join(parts, ",")
	}
	return "[object Object]"
}

func jsNumber(value json.Number) string {
	// An out-of-range literal parses to an infinity, as in JavaScript.
	number, _ := strconv.ParseFloat(value.String(), 64)
	switch {
	case math.IsInf(number, 1):
		return "Infinity"
	case math.IsInf(number, -1):
		return "-Infinity"
	case number == 0:
		return "0"
	}
	if magnitude := math.Abs(number); magnitude >= 1e21 || magnitude < 1e-6 {
		text := strconv.FormatFloat(number, 'e', -1, 64)
		text = strings.Replace(text, "e+0", "e+", 1)
		return strings.Replace(text, "e-0", "e-", 1)
	}
	return strconv.FormatFloat(number, 'f', -1, 64)
}

// quoted is JSON.stringify(value) for a finding's evidence. An absent value has
// no JSON form; it reads "undefined".
func quoted(value any, present bool) string {
	if !present {
		return "undefined"
	}
	var out strings.Builder
	writeJSON(&out, value, "", "")
	return out.String()
}

// writeJSON is JSON.stringify(value, null, step); an empty step is compact.
func writeJSON(out *strings.Builder, value any, step, indent string) {
	inner := indent + step
	newline := func(pad string) {
		if step != "" {
			out.WriteByte('\n')
			out.WriteString(pad)
		}
	}
	switch typed := value.(type) {
	case nil:
		out.WriteString("null")
	case bool:
		out.WriteString(strconv.FormatBool(typed))
	case string:
		writeString(out, typed)
	case json.Number:
		text := jsNumber(typed)
		if strings.HasSuffix(text, "Infinity") {
			text = "null"
		}
		out.WriteString(text)
	case []any:
		if len(typed) == 0 {
			out.WriteString("[]")
			return
		}
		out.WriteByte('[')
		for i, item := range typed {
			if i > 0 {
				out.WriteByte(',')
			}
			newline(inner)
			writeJSON(out, item, step, inner)
		}
		newline(indent)
		out.WriteByte(']')
	case *object:
		if len(typed.keys) == 0 {
			out.WriteString("{}")
			return
		}
		out.WriteByte('{')
		for i, key := range typed.keys {
			if i > 0 {
				out.WriteByte(',')
			}
			newline(inner)
			writeString(out, key)
			out.WriteByte(':')
			if step != "" {
				out.WriteByte(' ')
			}
			writeJSON(out, typed.values[key], step, inner)
		}
		newline(indent)
		out.WriteByte('}')
	}
}

func writeString(out *strings.Builder, value string) {
	out.WriteByte('"')
	for _, r := range value {
		switch r {
		case '"':
			out.WriteString(`\"`)
		case '\\':
			out.WriteString(`\\`)
		case '\b':
			out.WriteString(`\b`)
		case '\f':
			out.WriteString(`\f`)
		case '\n':
			out.WriteString(`\n`)
		case '\r':
			out.WriteString(`\r`)
		case '\t':
			out.WriteString(`\t`)
		default:
			if r < 0x20 {
				fmt.Fprintf(out, `\u%04x`, r)
			} else {
				out.WriteRune(r)
			}
		}
	}
	out.WriteByte('"')
}

// isJSSpace is the set matched by JavaScript's \s and removed by trim(); RE2's
// \s and unicode.IsSpace both differ from it.
func isJSSpace(r rune) bool {
	switch r {
	case '\t', '\n', '\v', '\f', '\r', ' ', 0x00a0, 0x1680, 0x2028, 0x2029, 0x202f, 0x205f, 0x3000, 0xfeff:
		return true
	}
	return r >= 0x2000 && r <= 0x200a
}

func jsTrim(value string) string {
	return strings.TrimFunc(value, isJSSpace)
}

// jsLength is String.prototype.length: UTF-16 code units.
func jsLength(value string) int {
	return len(utf16.Encode([]rune(value)))
}
