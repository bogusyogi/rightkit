package e2e

import (
	"encoding/json"
	"fmt"
	"sort"
	"strings"
	"testing"
)

// RustValueDebug renders a decoded JSON value the way Rust's `{:?}` renders a
// serde_json::Value, with object keys in sorted order.
func RustValueDebug(v any) string {
	switch x := v.(type) {
	case nil:
		return "Null"
	case bool:
		return fmt.Sprintf("Bool(%t)", x)
	case json.Number:
		return "Number(" + x.String() + ")"
	case string:
		return "String(" + RustDebugStr(x) + ")"
	case []any:
		parts := make([]string, len(x))
		for i, item := range x {
			parts[i] = RustValueDebug(item)
		}
		return "Array [" + strings.Join(parts, ", ") + "]"
	case map[string]any:
		keys := sortedKeys(x)
		parts := make([]string, len(keys))
		for i, key := range keys {
			parts[i] = RustDebugStr(key) + ": " + RustValueDebug(x[key])
		}
		return "Object {" + strings.Join(parts, ", ") + "}"
	}
	return fmt.Sprintf("Number(%v)", v)
}

// RustOptDebug renders an optional string as Rust's `{:?}` does: Some("x") or
// None.
func RustOptDebug(s string, ok bool) string {
	if !ok {
		return "None"
	}
	return "Some(" + RustDebugStr(s) + ")"
}

// RustSetDebug renders the keys of a set as Rust's `{:?}` renders a BTreeSet.
func RustSetDebug[V any](set map[string]V) string {
	keys := sortedKeys(set)
	for i, key := range keys {
		keys[i] = RustDebugStr(key)
	}
	return "{" + strings.Join(keys, ", ") + "}"
}

// RustMapDebug renders a map as Rust's `{:?}` renders a BTreeMap; each value
// goes through RustDebug.
func RustMapDebug[V any](m map[string]V) string {
	keys := sortedKeys(m)
	parts := make([]string, len(keys))
	for i, key := range keys {
		parts[i] = RustDebugStr(key) + ": " + RustDebug(m[key])
	}
	return "{" + strings.Join(parts, ", ") + "}"
}

func sortedKeys[V any](m map[string]V) []string {
	keys := make([]string, 0, len(m))
	for key := range m {
		keys = append(keys, key)
	}
	sort.Strings(keys)
	return keys
}

// TailRunes is the last n characters of s. Unlike Tail it counts characters,
// so it never cuts one in half.
func TailRunes(s string, n int) string {
	runes := []rune(s)
	if len(runes) > n {
		runes = runes[len(runes)-n:]
	}
	return string(runes)
}

// AssertJSONStr fails the test unless value is the JSON string want, or is not
// a string when want is nil.
func AssertJSONStr(t testing.TB, value any, want *string, msg string) {
	t.Helper()
	got, ok := JSONStr(value)
	if (want == nil && !ok) || (want != nil && ok && got == *want) {
		return
	}
	right := "None"
	if want != nil {
		right = RustOptDebug(*want, true)
	}
	t.Fatalf("assertion `left == right` failed: %s\n  left: %s\n right: %s", msg, RustOptDebug(got, ok), right)
}
