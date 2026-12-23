// Package ios holds the iOS QA tools: device readiness, screenshot evidence, the device trace summary,
// the real-Shortcut run and the signed Shortcut build. The app's values come from a JSON config.
package ios

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"math/big"
	"slices"
	"strconv"
	"strings"
	"unicode"
	"unicode/utf8"
)

// The files these tools read and write follow JavaScript's JSON rules: key order is kept, values are
// compared strictly and printed as JavaScript prints them.

// Object is a JSON object that keeps the order of its keys. A nil Object is empty.
type Object struct {
	keys   []string
	values map[string]any
}

// NewObject returns an empty object.
func NewObject() *Object { return &Object{values: map[string]any{}} }

// Set adds a key, or replaces its value where it already is, and returns the object.
func (o *Object) Set(key string, value any) *Object {
	if _, ok := o.values[key]; !ok {
		o.keys = append(o.keys, key)
	}
	o.values[key] = value
	return o
}

// Lookup returns the value of a key and whether the key is there.
func (o *Object) Lookup(key string) (any, bool) {
	if o == nil {
		return nil, false
	}
	value, ok := o.values[key]
	return value, ok
}

// Get returns the value of a key, or nil.
func (o *Object) Get(key string) any {
	value, _ := o.Lookup(key)
	return value
}

// Keys returns the keys in order.
func (o *Object) Keys() []string {
	if o == nil {
		return nil
	}
	return o.keys
}

// ParseJSON reads exactly one JSON value: *Object, []any, string, float64, bool or nil.
func ParseJSON(data []byte) (any, error) {
	if !json.Valid(data) {
		var ignored any
		if err := json.Unmarshal(data, &ignored); err != nil {
			return nil, err
		}
		return nil, errors.New("invalid JSON")
	}
	return parseValue(json.NewDecoder(bytes.NewReader(data)))
}

func parseValue(decoder *json.Decoder) (any, error) {
	token, err := decoder.Token()
	if err != nil {
		return nil, err
	}
	switch token {
	case json.Delim('{'):
		object := NewObject()
		for decoder.More() {
			key, err := decoder.Token()
			if err != nil {
				return nil, err
			}
			name, ok := key.(string)
			if !ok {
				return nil, errors.New("invalid JSON object key")
			}
			value, err := parseValue(decoder)
			if err != nil {
				return nil, err
			}
			object.Set(name, value)
		}
		_, err = decoder.Token()
		return object, err
	case json.Delim('['):
		list := []any{}
		for decoder.More() {
			value, err := parseValue(decoder)
			if err != nil {
				return nil, err
			}
			list = append(list, value)
		}
		_, err = decoder.Token()
		return list, err
	}
	return token, nil
}

// jsSame is JavaScript's === for two looked-up values: a missing key equals only a missing key, and
// objects and lists from separate reads never equal.
func jsSame(a any, aPresent bool, b any, bPresent bool) bool {
	if !aPresent || !bPresent {
		return aPresent == bPresent
	}
	switch value := a.(type) {
	case nil:
		return b == nil
	case string:
		other, ok := b.(string)
		return ok && value == other
	case float64:
		other, ok := b.(float64)
		return ok && value == other
	case bool:
		other, ok := b.(bool)
		return ok && value == other
	}
	return false
}

// isText reports whether the object's key holds exactly this string.
func isText(o *Object, key, want string) bool {
	value, ok := o.Get(key).(string)
	return ok && value == want
}

// isOneOf reports whether the object's key holds one of these strings.
func isOneOf(o *Object, key string, names []string) bool {
	value, ok := o.Get(key).(string)
	return ok && slices.Contains(names, value)
}

func truthy(value any) bool {
	switch v := value.(type) {
	case nil:
		return false
	case bool:
		return v
	case string:
		return v != ""
	case float64:
		return v != 0
	}
	return true
}

// Truthy reports whether JavaScript would treat the value as true.
func Truthy(value any) bool { return truthy(value) }

func jsNumber(v float64) string {
	switch {
	case v == 0:
		return "0"
	case math.IsNaN(v):
		return "NaN"
	case math.IsInf(v, 1):
		return "Infinity"
	case math.IsInf(v, -1):
		return "-Infinity"
	}
	text, _ := json.Marshal(v)
	return string(text)
}

// jsFixed is Number.prototype.toFixed: halves round away from zero.
func jsFixed(v float64, digits int) string {
	exact := new(big.Rat).SetFloat64(v)
	if exact == nil {
		return jsNumber(v)
	}
	return exact.FloatString(digits)
}

// jsString is JavaScript's String(value).
func jsString(value any, present bool) string {
	if !present {
		return "undefined"
	}
	switch v := value.(type) {
	case nil:
		return "null"
	case string:
		return v
	case float64:
		return jsNumber(v)
	case bool:
		return strconv.FormatBool(v)
	case []any:
		parts := make([]string, len(v))
		for i, item := range v {
			if item != nil {
				parts[i] = jsString(item, true)
			}
		}
		return strings.Join(parts, ",")
	}
	return "[object Object]"
}

func text(o *Object, key string) string {
	value, ok := o.Lookup(key)
	return jsString(value, ok)
}

func jsTrim(s string) string {
	return strings.TrimFunc(s, func(r rune) bool { return unicode.IsSpace(r) || r == '\ufeff' })
}

func splitLines(s string) []string {
	return strings.Split(strings.NewReplacer("\r\n", "\n", "\r", "\n").Replace(s), "\n")
}

// Stringify is JSON.stringify: indent "" gives one line; sorted orders every object's keys.
func Stringify(value any, indent string, sorted bool) string {
	var out strings.Builder
	stringify(&out, value, indent, "", sorted)
	return out.String()
}

func stringify(out *strings.Builder, value any, indent, margin string, sorted bool) {
	inner := margin + indent
	open := func(i int) {
		if i > 0 {
			out.WriteByte(',')
		}
		if indent != "" {
			out.WriteString("\n" + inner)
		}
	}
	closeWith := func(count int, mark byte) {
		if indent != "" && count > 0 {
			out.WriteString("\n" + margin)
		}
		out.WriteByte(mark)
	}
	switch v := value.(type) {
	case *Object:
		keys := slices.Clone(v.Keys())
		if sorted {
			slices.Sort(keys)
		}
		// JavaScript lists array-index keys first, in number order.
		slices.SortStableFunc(keys, compareIndexKeys)
		out.WriteByte('{')
		for i, key := range keys {
			open(i)
			quote(out, key)
			out.WriteByte(':')
			if indent != "" {
				out.WriteByte(' ')
			}
			stringify(out, v.values[key], indent, inner, sorted)
		}
		closeWith(len(keys), '}')
	case []any:
		out.WriteByte('[')
		for i, item := range v {
			open(i)
			stringify(out, item, indent, inner, sorted)
		}
		closeWith(len(v), ']')
	case string:
		quote(out, v)
	case float64:
		if math.IsNaN(v) || math.IsInf(v, 0) {
			out.WriteString("null")
		} else {
			out.WriteString(jsNumber(v))
		}
	case int:
		out.WriteString(strconv.Itoa(v))
	case bool:
		out.WriteString(strconv.FormatBool(v))
	default:
		out.WriteString("null")
	}
}

func compareIndexKeys(a, b string) int {
	index := func(s string) (uint64, bool) {
		n, err := strconv.ParseUint(s, 10, 32)
		return n, err == nil && n < math.MaxUint32 && strconv.FormatUint(n, 10) == s
	}
	x, xok := index(a)
	y, yok := index(b)
	switch {
	case xok && yok && x < y:
		return -1
	case xok && yok && x > y:
		return 1
	case xok && !yok:
		return -1
	case !xok && yok:
		return 1
	}
	return 0
}

func quote(out *strings.Builder, s string) {
	out.WriteByte('"')
	for len(s) > 0 {
		r, size := utf8.DecodeRuneInString(s)
		s = s[size:]
		switch r {
		case '"', '\\':
			out.WriteByte('\\')
			out.WriteRune(r)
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
