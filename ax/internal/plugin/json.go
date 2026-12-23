package plugin

import (
	"bytes"
	"encoding/json"
	"fmt"
	"math"
	"sort"
	"strconv"
	"strings"
	"unicode"
)

// object is a JSON object that keeps its key order, because findings are
// reported and scaffolded files are written in the order the keys appear.
type object struct {
	keys []string
	vals map[string]any
}

func newObject() *object { return &object{vals: map[string]any{}} }

// obj builds an object from alternating key, value arguments.
func obj(pairs ...any) *object {
	out := newObject()
	for i := 0; i+1 < len(pairs); i += 2 {
		key, _ := pairs[i].(string)
		out.set(key, pairs[i+1])
	}
	return out
}

// set keeps the first position of a repeated key and its last value, as
// JSON.parse does.
func (o *object) set(key string, value any) {
	if _, present := o.vals[key]; !present {
		o.keys = append(o.keys, key)
	}
	o.vals[key] = value
}

// get is safe on a nil object.
func (o *object) get(key string) (any, bool) {
	if o == nil {
		return nil, false
	}
	value, present := o.vals[key]
	return value, present
}

func (o *object) value(key string) any {
	value, _ := o.get(key)
	return value
}

func (o *object) str(key string) (string, bool) {
	text, ok := o.value(key).(string)
	return text, ok
}

// decodeOrdered parses JSON text, keeping object key order.
func decodeOrdered(data []byte) (any, error) {
	var probe any
	if err := json.Unmarshal(data, &probe); err != nil {
		return nil, err
	}
	return readValue(json.NewDecoder(bytes.NewReader(data)))
}

func readValue(decoder *json.Decoder) (any, error) {
	token, err := decoder.Token()
	if err != nil {
		return nil, err
	}
	delim, isDelim := token.(json.Delim)
	if !isDelim {
		return token, nil
	}
	if delim == '{' {
		out := newObject()
		for decoder.More() {
			keyToken, err := decoder.Token()
			if err != nil {
				return nil, err
			}
			key, _ := keyToken.(string)
			value, err := readValue(decoder)
			if err != nil {
				return nil, err
			}
			out.set(key, value)
		}
		_, err = decoder.Token()
		return out, err
	}
	out := []any{}
	for decoder.More() {
		value, err := readValue(decoder)
		if err != nil {
			return nil, err
		}
		out = append(out, value)
	}
	_, err = decoder.Token()
	return out, err
}

// plain converts to the value shape schema.Validate expects.
func plain(value any) any {
	switch v := value.(type) {
	case *object:
		out := make(map[string]any, len(v.keys))
		for _, key := range v.keys {
			out[key] = plain(v.vals[key])
		}
		return out
	case []any:
		out := make([]any, len(v))
		for i := range v {
			out[i] = plain(v[i])
		}
		return out
	}
	return value
}

// quoteJSON matches JavaScript's JSON.stringify of a string.
func quoteJSON(text string) string {
	var b strings.Builder
	b.WriteByte('"')
	for _, r := range text {
		switch r {
		case '"':
			b.WriteString(`\"`)
		case '\\':
			b.WriteString(`\\`)
		case '\b':
			b.WriteString(`\b`)
		case '\f':
			b.WriteString(`\f`)
		case '\n':
			b.WriteString(`\n`)
		case '\r':
			b.WriteString(`\r`)
		case '\t':
			b.WriteString(`\t`)
		default:
			if r < 0x20 {
				fmt.Fprintf(&b, `\u%04x`, r)
			} else {
				b.WriteRune(r)
			}
		}
	}
	b.WriteByte('"')
	return b.String()
}

func formatNumber(n float64) string {
	if n == 0 {
		return "0"
	}
	if math.Abs(n) >= 1e-6 && math.Abs(n) < 1e21 {
		return strconv.FormatFloat(n, 'f', -1, 64)
	}
	text := strconv.FormatFloat(n, 'e', -1, 64)
	text = strings.Replace(text, "e+0", "e+", 1)
	return strings.Replace(text, "e-0", "e-", 1)
}

// stringify matches JSON.stringify(value, null, 2) when pretty is true and
// JSON.stringify(value) when it is false.
func stringify(value any, pretty bool) string {
	var b strings.Builder
	writeValue(&b, value, pretty, "")
	return b.String()
}

func writeValue(b *strings.Builder, value any, pretty bool, indent string) {
	inner := indent + "  "
	separate := func(index int) {
		if index > 0 {
			b.WriteByte(',')
		}
		if pretty {
			b.WriteByte('\n')
			b.WriteString(inner)
		}
	}
	closeWith := func(count int, mark byte) {
		if pretty && count > 0 {
			b.WriteByte('\n')
			b.WriteString(indent)
		}
		b.WriteByte(mark)
	}
	switch v := value.(type) {
	case nil:
		b.WriteString("null")
	case bool:
		b.WriteString(strconv.FormatBool(v))
	case float64:
		b.WriteString(formatNumber(v))
	case int:
		b.WriteString(strconv.Itoa(v))
	case string:
		b.WriteString(quoteJSON(v))
	case []any:
		b.WriteByte('[')
		for i, item := range v {
			separate(i)
			writeValue(b, item, pretty, inner)
		}
		closeWith(len(v), ']')
	case *object:
		b.WriteByte('{')
		for i, key := range v.keys {
			separate(i)
			b.WriteString(quoteJSON(key))
			b.WriteByte(':')
			if pretty {
				b.WriteByte(' ')
			}
			writeValue(b, v.vals[key], pretty, inner)
		}
		closeWith(len(v.keys), '}')
	case map[string]any:
		keys := make([]string, 0, len(v))
		for key := range v {
			keys = append(keys, key)
		}
		sort.Strings(keys)
		out := newObject()
		for _, key := range keys {
			out.set(key, v[key])
		}
		writeValue(b, out, pretty, indent)
	default:
		b.WriteString("null")
	}
}

// truthy is JavaScript truthiness for a decoded JSON value.
func truthy(value any) bool {
	switch v := value.(type) {
	case nil:
		return false
	case bool:
		return v
	case float64:
		return v != 0
	case string:
		return v != ""
	}
	return true
}

// jsString renders a value inside a template literal.
func jsString(value any) string {
	if text, ok := value.(string); ok {
		return text
	}
	return stringify(value, false)
}

// jsSpaceClass is the body of a regexp class equal to JavaScript's \s; RE2's
// own \s is ASCII only and lacks \v.
const jsSpaceClass = `\t\n\x0B\f\r \p{Z}\x{FEFF}`

func isJSSpace(r rune) bool {
	switch r {
	case '\t', '\n', '\v', '\f', '\r', ' ', 0xFEFF, 0x2028, 0x2029:
		return true
	}
	return unicode.Is(unicode.Zs, r)
}

func jsTrim(text string) string { return strings.TrimFunc(text, isJSSpace) }

func jsFields(text string) []string { return strings.FieldsFunc(text, isJSSpace) }

func firstField(text string) string {
	if fields := jsFields(text); len(fields) > 0 {
		return fields[0]
	}
	return ""
}
