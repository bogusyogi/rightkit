package canonicaleval

import (
	"fmt"
	"strconv"
	"strings"
	"unicode/utf16"
)

func pyFloat(value float64) string {
	scientific := strconv.FormatFloat(value, 'e', -1, 64)
	at := strings.LastIndexByte(scientific, 'e')
	if at < 0 {
		return scientific
	}
	exponent, err := strconv.Atoi(scientific[at+1:])
	if err != nil || exponent < -4 || exponent >= 16 {
		return scientific
	}
	fixed := strconv.FormatFloat(value, 'f', -1, 64)
	if !strings.Contains(fixed, ".") {
		fixed += ".0"
	}
	return fixed
}

func pyString(value string) string {
	var out strings.Builder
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
			switch {
			case r >= ' ' && r <= '~':
				out.WriteRune(r)
			case r > 0xffff:
				high, low := utf16.EncodeRune(r)
				fmt.Fprintf(&out, `\u%04x\u%04x`, high, low)
			default:
				fmt.Fprintf(&out, `\u%04x`, r)
			}
		}
	}
	out.WriteByte('"')
	return out.String()
}

type member struct {
	key   string
	value string
}

func pyObject(depth int, members []member) string {
	items := make([]string, len(members))
	for i, m := range members {
		items[i] = pyString(m.key) + ": " + m.value
	}
	return pyContainer(depth, "{", items, "}")
}

func pyContainer(depth int, open string, items []string, close string) string {
	if len(items) == 0 {
		return open + close
	}
	inner := strings.Repeat("  ", depth+1)
	return open + "\n" + inner + strings.Join(items, ",\n"+inner) + "\n" + strings.Repeat("  ", depth) + close
}
