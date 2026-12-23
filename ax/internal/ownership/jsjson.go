package ownership

// The packet digests are taken over JSON.stringify output, so the Node bytes
// have to be reproduced exactly: object key order as parsed (array-index keys
// first), ECMAScript number formatting and no HTML or U+2028 escaping.

import (
	"bytes"
	"encoding/json"
	"errors"
	"math"
	"slices"
	"strconv"
	"strings"
	"unicode/utf8"
)

// object is a JSON object that remembers the order its keys were first set in.
type object struct {
	keys []string
	m    map[string]any
}

func newObject() *object { return &object{m: map[string]any{}} }

// set keeps the first position of a repeated key and the last value, as JSON.parse does.
func (o *object) set(key string, value any) *object {
	if _, ok := o.m[key]; !ok {
		o.keys = append(o.keys, key)
	}
	o.m[key] = value
	return o
}

// MarshalJSON lets a value returned by ReadJSON be marshalled again.
func (o *object) MarshalJSON() ([]byte, error) { return stringify(o, ""), nil }

// get is property access that yields nil for anything that is not an object.
func get(value any, keys ...string) any {
	for _, key := range keys {
		o, ok := value.(*object)
		if !ok {
			return nil
		}
		value = o.m[key]
	}
	return value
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
		return v != 0 && !math.IsNaN(v)
	}
	return true
}

func parseJSON(data []byte) (any, error) {
	if !json.Valid(data) {
		var discard any
		if err := json.Unmarshal(data, &discard); err != nil {
			return nil, err
		}
		return nil, errors.New("invalid JSON")
	}
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.UseNumber()
	return parseValue(decoder)
}

func parseValue(decoder *json.Decoder) (any, error) {
	token, err := decoder.Token()
	if err != nil {
		return nil, err
	}
	switch t := token.(type) {
	case json.Number:
		// Out of range gives an infinity, which stringify writes as null like JS.
		number, _ := strconv.ParseFloat(t.String(), 64)
		return number, nil
	case json.Delim:
		if t == '[' {
			list := []any{}
			for decoder.More() {
				item, err := parseValue(decoder)
				if err != nil {
					return nil, err
				}
				list = append(list, item)
			}
			_, err = decoder.Token()
			return list, err
		}
		result := newObject()
		for decoder.More() {
			keyToken, err := decoder.Token()
			if err != nil {
				return nil, err
			}
			key, _ := keyToken.(string)
			item, err := parseValue(decoder)
			if err != nil {
				return nil, err
			}
			result.set(key, item)
		}
		_, err = decoder.Token()
		return result, err
	}
	return token, nil
}

func encodeJSON(value any) ([]byte, error) {
	var buffer bytes.Buffer
	encoder := json.NewEncoder(&buffer)
	encoder.SetEscapeHTML(false)
	if err := encoder.Encode(value); err != nil {
		return nil, err
	}
	return bytes.TrimSuffix(buffer.Bytes(), []byte("\n")), nil
}

// toValue turns any marshallable Go value into the parsed form.
func toValue(value any) (any, error) {
	data, err := encodeJSON(value)
	if err != nil {
		return nil, err
	}
	return parseJSON(data)
}

// stringify is JSON.stringify(value) when indent is "" and
// JSON.stringify(value, null, indent) otherwise.
func stringify(value any, indent string) []byte {
	var buffer bytes.Buffer
	writeValue(&buffer, value, indent, "")
	return buffer.Bytes()
}

func writeValue(b *bytes.Buffer, value any, indent, current string) {
	inner := current + indent
	newline := func(prefix string) {
		if indent != "" {
			b.WriteByte('\n')
			b.WriteString(prefix)
		}
	}
	switch v := value.(type) {
	case bool:
		b.WriteString(strconv.FormatBool(v))
	case string:
		writeString(b, v)
	case float64:
		b.WriteString(formatNumber(v))
	case []any:
		if len(v) == 0 {
			b.WriteString("[]")
			return
		}
		b.WriteByte('[')
		for i, item := range v {
			if i > 0 {
				b.WriteByte(',')
			}
			newline(inner)
			writeValue(b, item, indent, inner)
		}
		newline(current)
		b.WriteByte(']')
	case *object:
		if len(v.keys) == 0 {
			b.WriteString("{}")
			return
		}
		b.WriteByte('{')
		for i, key := range jsKeys(v.keys) {
			if i > 0 {
				b.WriteByte(',')
			}
			newline(inner)
			writeString(b, key)
			b.WriteByte(':')
			if indent != "" {
				b.WriteByte(' ')
			}
			writeValue(b, v.m[key], indent, inner)
		}
		newline(current)
		b.WriteByte('}')
	default:
		b.WriteString("null")
	}
}

func arrayIndex(key string) (uint64, bool) {
	n, err := strconv.ParseUint(key, 10, 32)
	if err != nil || n == math.MaxUint32 || strconv.FormatUint(n, 10) != key {
		return 0, false
	}
	return n, true
}

// jsKeys orders keys as a JS object enumerates them.
func jsKeys(keys []string) []string {
	ordered := slices.Clone(keys)
	slices.SortStableFunc(ordered, func(left, right string) int {
		l, lok := arrayIndex(left)
		r, rok := arrayIndex(right)
		switch {
		case lok && rok:
			if l < r {
				return -1
			}
			if l > r {
				return 1
			}
			return 0
		case lok:
			return -1
		case rok:
			return 1
		}
		return 0
	})
	return ordered
}

func writeString(b *bytes.Buffer, value string) {
	const hexDigits = "0123456789abcdef"
	b.WriteByte('"')
	for _, r := range value {
		switch r {
		case '"':
			b.WriteString(`\"`)
		case '\\':
			b.WriteString(`\\`)
		case '\b':
			b.WriteString(`\b`)
		case '\t':
			b.WriteString(`\t`)
		case '\n':
			b.WriteString(`\n`)
		case '\f':
			b.WriteString(`\f`)
		case '\r':
			b.WriteString(`\r`)
		default:
			if r < 0x20 {
				b.WriteString(`\u00`)
				b.WriteByte(hexDigits[r>>4])
				b.WriteByte(hexDigits[r&0xf])
			} else {
				b.WriteRune(r)
			}
		}
	}
	b.WriteByte('"')
}

func formatNumber(f float64) string {
	if math.IsNaN(f) || math.IsInf(f, 0) {
		return "null"
	}
	if f == 0 {
		return "0"
	}
	if abs := math.Abs(f); abs >= 1e-6 && abs < 1e21 {
		return strconv.FormatFloat(f, 'f', -1, 64)
	}
	text := strconv.FormatFloat(f, 'e', -1, 64)
	mantissa, exponent, _ := strings.Cut(text, "e")
	return mantissa + "e" + exponent[:1] + strings.TrimLeft(exponent[1:], "0")
}

// decodeUTF8 matches Node's Buffer.toString("utf8"): one U+FFFD for each maximal
// invalid subpart, where strings.ToValidUTF8 would give one for a whole run.
func decodeUTF8(data []byte) string {
	if utf8.Valid(data) {
		return string(data)
	}
	var b strings.Builder
	for i := 0; i < len(data); {
		r, size := utf8.DecodeRune(data[i:])
		if r != utf8.RuneError || size > 1 {
			b.WriteRune(r)
			i += size
			continue
		}
		lead := data[i]
		need := 0
		low, high := byte(0x80), byte(0xbf)
		switch {
		case lead >= 0xc2 && lead <= 0xdf:
			need = 1
		case lead >= 0xe0 && lead <= 0xef:
			need = 2
			if lead == 0xe0 {
				low = 0xa0
			}
			if lead == 0xed {
				high = 0x9f
			}
		case lead >= 0xf0 && lead <= 0xf4:
			need = 3
			if lead == 0xf0 {
				low = 0x90
			}
			if lead == 0xf4 {
				high = 0x8f
			}
		}
		n := 1
		for n <= need && i+n < len(data) && data[i+n] >= low && data[i+n] <= high {
			low, high = 0x80, 0xbf
			n++
		}
		b.WriteRune(utf8.RuneError)
		i += n
	}
	return b.String()
}
