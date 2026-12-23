package e2e

import (
	"bytes"
	"encoding/json"
	"fmt"
	"strings"
	"unicode/utf8"
)

// PyDumps writes JSON with the spacing and escaping of Python's json.dumps.
func PyDumps(v any) string {
	return pyDumps(v, true)
}

func PyDumpsUnicode(v any) string {
	return pyDumps(v, false)
}

func pyDumps(v any, ascii bool) string {
	var buf bytes.Buffer
	enc := json.NewEncoder(&buf)
	enc.SetEscapeHTML(false)
	if enc.Encode(v) != nil {
		return "null"
	}
	dec := json.NewDecoder(bytes.NewReader(bytes.TrimRight(buf.Bytes(), "\n")))
	dec.UseNumber()
	var out strings.Builder
	pyWrite(dec, &out, ascii)
	return out.String()
}

func pyQuote(s string, ascii bool) string {
	var buf bytes.Buffer
	enc := json.NewEncoder(&buf)
	enc.SetEscapeHTML(false)
	enc.Encode(s)
	text := strings.TrimRight(buf.String(), "\n")
	if !ascii {
		return text
	}
	var out strings.Builder
	for len(text) > 0 {
		r, size := utf8.DecodeRuneInString(text)
		text = text[size:]
		switch {
		case r < 0x80:
			out.WriteRune(r)
		case r >= 0x10000:
			r -= 0x10000
			fmt.Fprintf(&out, "\\u%04x\\u%04x", 0xd800+(r>>10), 0xdc00+(r&0x3ff))
		default:
			fmt.Fprintf(&out, "\\u%04x", r)
		}
	}
	return out.String()
}

func pyWrite(dec *json.Decoder, out *strings.Builder, ascii bool) {
	token, err := dec.Token()
	if err != nil {
		return
	}
	switch t := token.(type) {
	case json.Delim:
		if t == '{' {
			out.WriteString("{")
			first := true
			for dec.More() {
				if !first {
					out.WriteString(", ")
				}
				first = false
				key, _ := dec.Token()
				out.WriteString(pyQuote(key.(string), ascii))
				out.WriteString(": ")
				pyWrite(dec, out, ascii)
			}
			dec.Token()
			out.WriteString("}")
			return
		}
		out.WriteString("[")
		first := true
		for dec.More() {
			if !first {
				out.WriteString(", ")
			}
			first = false
			pyWrite(dec, out, ascii)
		}
		dec.Token()
		out.WriteString("]")
	case string:
		out.WriteString(pyQuote(t, ascii))
	case json.Number:
		out.WriteString(t.String())
	case bool:
		if t {
			out.WriteString("true")
		} else {
			out.WriteString("false")
		}
	case nil:
		out.WriteString("null")
	}
}
