package stepplugin

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"math"
	"strconv"
	"strings"
	"unicode/utf8"
)

// Float is a JSON number that is not a whole number on the wire. It is written the way the runner's own JSON writer
// writes a float: 2.0 stays `2.0`, and a value that is not finite is `null`.
type Float float64

// MarshalJSON writes the float.
func (v Float) MarshalJSON() ([]byte, error) {
	x := float64(v)
	if math.IsNaN(x) || math.IsInf(x, 0) {
		return []byte("null"), nil
	}
	if a := math.Abs(x); a == 0 || (a >= 1e-5 && a < 1e16) {
		s := strconv.FormatFloat(x, 'f', -1, 64)
		if !strings.Contains(s, ".") {
			s += ".0"
		}
		return []byte(s), nil
	}
	mantissa, exponent, _ := strings.Cut(strconv.FormatFloat(x, 'e', -1, 64), "e")
	sign := ""
	if strings.HasPrefix(exponent, "-") {
		sign = "-"
	}
	exponent = strings.TrimLeft(strings.TrimLeft(exponent, "+-"), "0")
	return []byte(mantissa + "e" + sign + exponent), nil
}

// normalize leaves whole numbers as json.Number and makes every other number a Float.
func normalize(v any) any {
	switch x := v.(type) {
	case json.Number:
		if x != "-0" {
			if _, err := strconv.ParseInt(x.String(), 10, 64); err == nil {
				return x
			}
			if _, err := strconv.ParseUint(x.String(), 10, 64); err == nil {
				return x
			}
		}
		f, _ := x.Float64()
		return Float(f)
	case []any:
		for i, item := range x {
			x[i] = normalize(item)
		}
	case map[string]any:
		for k, item := range x {
			x[k] = normalize(item)
		}
	}
	return v
}

// ParseJSON reads exactly one JSON value; anything after it is an error. Whole numbers are json.Number, others Float.
func ParseJSON(text string) (any, error) {
	decoder := json.NewDecoder(strings.NewReader(text))
	decoder.UseNumber()
	var value any
	if err := decoder.Decode(&value); err != nil {
		return nil, err
	}
	if _, err := decoder.Token(); !errors.Is(err, io.EOF) {
		return nil, errors.New("trailing characters")
	}
	return normalize(value), nil
}

// marshal is compact JSON without HTML escaping.
func marshal(value any) ([]byte, error) {
	var buf bytes.Buffer
	encoder := json.NewEncoder(&buf)
	encoder.SetEscapeHTML(false)
	if err := encoder.Encode(value); err != nil {
		return nil, err
	}
	return bytes.TrimSuffix(buf.Bytes(), []byte("\n")), nil
}

func asUint(v any) (uint64, bool) {
	n, ok := v.(json.Number)
	if !ok {
		return 0, false
	}
	u, err := strconv.ParseUint(n.String(), 10, 64)
	return u, err == nil
}

func isUint(v any, want uint64) bool {
	n, ok := asUint(v)
	return ok && n == want
}

func asInt(v any) (int64, bool) {
	n, ok := v.(json.Number)
	if !ok {
		return 0, false
	}
	i, err := strconv.ParseInt(n.String(), 10, 64)
	return i, err == nil
}

func asFloat(v any) (float64, bool) {
	switch n := v.(type) {
	case json.Number:
		f, err := n.Float64()
		return f, err == nil
	case Float:
		return float64(n), true
	}
	return 0, false
}

// field is v[key] when v is an object, else nil.
func field(v any, key string) any {
	m, _ := v.(map[string]any)
	return m[key]
}

// lossy is the bytes as text, each maximal invalid part replaced by one U+FFFD.
func lossy(b []byte) string {
	if utf8.Valid(b) {
		return string(b)
	}
	var out strings.Builder
	for len(b) > 0 {
		r, size := utf8.DecodeRune(b)
		if r != utf8.RuneError || size > 1 {
			out.Write(b[:size])
			b = b[size:]
			continue
		}
		out.WriteRune(utf8.RuneError)
		b = b[invalidPrefix(b):]
	}
	return out.String()
}

func invalidPrefix(b []byte) int {
	lo, hi, need := byte(0x80), byte(0xBF), 0
	switch c := b[0]; {
	case c >= 0xC2 && c <= 0xDF:
		need = 1
	case c == 0xE0:
		lo, need = 0xA0, 2
	case c == 0xED:
		hi, need = 0x9F, 2
	case c >= 0xE1 && c <= 0xEF:
		need = 2
	case c == 0xF0:
		lo, need = 0x90, 3
	case c == 0xF4:
		hi, need = 0x8F, 3
	case c >= 0xF1 && c <= 0xF3:
		need = 3
	default:
		return 1
	}
	n := 1
	for ; n <= need && n < len(b); n++ {
		if b[n] < lo || b[n] > hi {
			break
		}
		lo, hi = 0x80, 0xBF
	}
	return n
}
