package e2e

import (
	"encoding/json"
	"strconv"
	"strings"
)

// JSONEqual compares two values from DecodeJSON as serde_json compares
// Values: numbers by kind (unsigned, negative, float) and value, so 1 and 1.0
// differ while 1.0 and 1.00 are equal.
func JSONEqual(a, b any) bool {
	switch x := a.(type) {
	case nil:
		return b == nil
	case bool:
		y, ok := b.(bool)
		return ok && x == y
	case string:
		y, ok := b.(string)
		return ok && x == y
	case []any:
		y, ok := b.([]any)
		if !ok || len(x) != len(y) {
			return false
		}
		for i := range x {
			if !JSONEqual(x[i], y[i]) {
				return false
			}
		}
		return true
	case map[string]any:
		y, ok := b.(map[string]any)
		if !ok || len(x) != len(y) {
			return false
		}
		for key, value := range x {
			other, present := y[key]
			if !present || !JSONEqual(value, other) {
				return false
			}
		}
		return true
	}
	xn, ok := a.(json.Number)
	if !ok {
		return false
	}
	yn, ok := b.(json.Number)
	return ok && jsonNumberOf(xn.String()) == jsonNumberOf(yn.String())
}

type jsonNumber struct {
	kind     int
	unsigned uint64
	negative int64
	float    float64
}

func jsonNumberOf(s string) jsonNumber {
	if !strings.ContainsAny(s, ".eE") {
		if u, err := strconv.ParseUint(s, 10, 64); err == nil {
			return jsonNumber{kind: 0, unsigned: u}
		}
		if i, err := strconv.ParseInt(s, 10, 64); err == nil && i < 0 {
			return jsonNumber{kind: 1, negative: i}
		}
	}
	f, _ := strconv.ParseFloat(s, 64)
	return jsonNumber{kind: 2, float: f}
}

// FirstJSONLine decodes the first line of text that starts with "{". It
// reports false when there is no such line or that line is not one JSON value.
func FirstJSONLine(text string) (any, bool) {
	for _, line := range RustLines(text) {
		if strings.HasPrefix(line, "{") {
			value, err := DecodeJSON(line)
			return value, err == nil
		}
	}
	return nil, false
}

// CollectJSONFields adds to found the string member named field of every
// element of every array held under one of the given keys, at any depth.
func CollectJSONFields(value any, found map[string]struct{}, field string, arrays ...string) {
	switch v := value.(type) {
	case map[string]any:
		for key, inner := range v {
			for _, name := range arrays {
				if key != name {
					continue
				}
				if items, ok := inner.([]any); ok {
					for _, item := range items {
						if s, ok := JSONStr(JSONAt(item, field)); ok {
							found[s] = struct{}{}
						}
					}
				}
			}
			CollectJSONFields(inner, found, field, arrays...)
		}
	case []any:
		for _, inner := range v {
			CollectJSONFields(inner, found, field, arrays...)
		}
	}
}
