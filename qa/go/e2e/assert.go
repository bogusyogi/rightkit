package e2e

import (
	"fmt"
	"reflect"
	"strconv"
	"strings"
	"testing"
	"time"
)

func RustDuration(d time.Duration) string {
	n := d.Nanoseconds()
	if n < 0 {
		n = 0
	}
	frac := func(whole, rest int64, digits int) string {
		s := strconv.FormatInt(whole, 10)
		if rest == 0 {
			return s
		}
		r := fmt.Sprintf("%0*d", digits, rest)
		return s + "." + strings.TrimRight(r, "0")
	}
	switch {
	case n >= int64(time.Second):
		return frac(n/int64(time.Second), n%int64(time.Second), 9) + "s"
	case n >= int64(time.Millisecond):
		return frac(n/int64(time.Millisecond), n%int64(time.Millisecond), 6) + "ms"
	case n >= int64(time.Microsecond):
		return frac(n/int64(time.Microsecond), n%int64(time.Microsecond), 3) + "µs"
	default:
		return strconv.FormatInt(n, 10) + "ns"
	}
}

func RustDebugStr(s string) string { return strconv.Quote(s) }

func RustDebugStrs(items []string) string {
	quoted := make([]string, len(items))
	for i, s := range items {
		quoted[i] = RustDebugStr(s)
	}
	return "[" + strings.Join(quoted, ", ") + "]"
}

func RustDebugU32s(items []uint32) string {
	parts := make([]string, len(items))
	for i, n := range items {
		parts[i] = strconv.FormatUint(uint64(n), 10)
	}
	return "[" + strings.Join(parts, ", ") + "]"
}

func RustDebug(v any) string {
	switch x := v.(type) {
	case string:
		return RustDebugStr(x)
	case []string:
		return RustDebugStrs(x)
	case []uint32:
		return RustDebugU32s(x)
	case time.Duration:
		return RustDuration(x)
	case fmt.Stringer:
		return x.String()
	case nil:
		return "Null"
	}
	return fmt.Sprintf("%v", v)
}

func AssertEqual(t testing.TB, left, right any, msg string) {
	t.Helper()
	if reflect.DeepEqual(left, right) {
		return
	}
	head := "assertion `left == right` failed"
	if msg != "" {
		head += ": " + msg
	}
	t.Fatalf("%s\n  left: %s\n right: %s", head, RustDebug(left), RustDebug(right))
}

func AssertNotEqual(t testing.TB, left, right any, msg string) {
	t.Helper()
	if !reflect.DeepEqual(left, right) {
		return
	}
	head := "assertion `left != right` failed"
	if msg != "" {
		head += ": " + msg
	}
	t.Fatalf("%s\n  left: %s\n right: %s", head, RustDebug(left), RustDebug(right))
}

func RustLines(s string) []string {
	if s == "" {
		return nil
	}
	parts := strings.Split(s, "\n")
	if parts[len(parts)-1] == "" {
		parts = parts[:len(parts)-1]
	}
	for i, p := range parts {
		parts[i] = strings.TrimSuffix(p, "\r")
	}
	return parts
}
