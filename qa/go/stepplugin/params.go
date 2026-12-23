package stepplugin

import (
	"encoding/json"
	"fmt"
	"math"
	"strconv"
	"time"
)

// Params are a step's parameters.
type Params = map[string]any

// StrOf is the string at key, if it is a string.
func StrOf(p Params, key string) (string, bool) {
	s, ok := p[key].(string)
	return s, ok
}

// ReqStr is the string at key, which must be there and not empty.
func ReqStr(p Params, key string) (string, error) {
	if s, ok := StrOf(p, key); ok && s != "" {
		return s, nil
	}
	return "", fmt.Errorf("the step needs the string `%s`", key)
}

// U64Of is the whole number at key, or nil when the step has none.
func U64Of(p Params, key string) (*uint64, error) {
	v := p[key]
	if v == nil {
		return nil, nil
	}
	n, ok := asUint(v)
	if !ok {
		return nil, fmt.Errorf("`%s` must be a non-negative whole number", key)
	}
	return &n, nil
}

// BoolOf is the boolean at key; anything else is false.
func BoolOf(p Params, key string) bool {
	b, _ := p[key].(bool)
	return b
}

// StrList is the array at key as strings, booleans and numbers written out; empty when the step has none.
func StrList(p Params, key string) ([]string, error) {
	bad := fmt.Errorf("`%s` must be an array of strings", key)
	out := []string{}
	if p[key] == nil {
		return out, nil
	}
	items, ok := p[key].([]any)
	if !ok {
		return nil, bad
	}
	for _, item := range items {
		switch x := item.(type) {
		case string:
			out = append(out, x)
		case bool:
			out = append(out, strconv.FormatBool(x))
		case json.Number:
			out = append(out, x.String())
		case Float:
			text, err := marshal(x)
			if err != nil {
				return nil, bad
			}
			out = append(out, string(text))
		default:
			return nil, bad
		}
	}
	return out, nil
}

// Budget is how long a step may work: `timeout_s` less two seconds for the answer, at least one second, or defaultS.
func Budget(p Params, defaultS uint64) time.Duration {
	if s, ok := asFloat(p["timeout_s"]); ok && !math.IsInf(s, 0) && !math.IsNaN(s) && s > 0 {
		ns := math.Max(s-2, 1) * float64(time.Second)
		if ns >= math.MaxInt64 {
			return math.MaxInt64
		}
		return time.Duration(ns)
	}
	return time.Duration(defaultS) * time.Second
}
