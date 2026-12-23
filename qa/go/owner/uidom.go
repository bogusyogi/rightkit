package owner

import (
	"errors"
	"fmt"
	"regexp"
	"slices"
	"strconv"
	"strings"
)

// PageReader reads the app's windows. *OwnerApp is one.
type PageReader interface {
	Dom(l Locator, all bool, window string) (DomReply, error)
	Ax(target, window string) (AxReply, error)
}

// UIDom is the `ui_dom` step: the elements that `selector`, `text` or `role` (with `name`) point at, in the
// webview or in the native window `target`. `all` asks for every match, else the first. No match is not an
// error: `count` is 0.
func UIDom(r PageReader, p Params) (Params, error) {
	for key := range p {
		if !slices.Contains([]string{"selector", "text", "role", "name", "all", "target"}, key) {
			return nil, fmt.Errorf("no driver here for ui_dom with `%s`", key)
		}
	}
	at, err := PickOf(p)
	if err != nil {
		return nil, err
	}
	if at == nil {
		return nil, errors.New("ui_dom needs `selector`, `text` or `role`")
	}
	target, _ := p["target"].(string)
	target = strings.TrimSpace(target)
	all, _ := p["all"].(bool)
	if target == "" || target == "webview" {
		reply, err := r.Dom(at.Locator(), all, "")
		if err != nil {
			return nil, err
		}
		found := []any{}
		for _, m := range reply.Matches {
			found = append(found, webElement(m))
		}
		return Params{"target": "webview", "count": reply.Count, "elements": found}, nil
	}
	hits, err := NativeHits(r, target, *at)
	if err != nil {
		return nil, err
	}
	count := len(hits)
	if !all && count > 1 {
		hits = hits[:1]
	}
	return Params{"target": target, "count": count, "elements": hits}, nil
}

// Pick is what a step points at: By is "selector", "text" or "role", and Name narrows a role.
type Pick struct {
	By, Value string
	Name      *string
}

// PickOf reads the Pick of a step's parameters; nil with no error when they name none.
func PickOf(p Params) (*Pick, error) {
	var found *Pick
	for _, by := range []string{"selector", "text", "role"} {
		if v, ok := p[by].(string); ok {
			if found != nil {
				return nil, errors.New("name one of selector, text or role")
			}
			found = &Pick{By: by, Value: v}
		}
	}
	if name, ok := p["name"].(string); ok && found != nil && found.By == "role" {
		found.Name = &name
	}
	return found, nil
}

// Locator is the Pick as a webview order means it.
func (k Pick) Locator() Locator {
	switch k.By {
	case "text":
		return Text(k.Value)
	case "role":
		return Role(k.Value, k.Name)
	}
	return Css(CSSOf(k.Value))
}

// Describe is the Pick as an error names it.
func (k Pick) Describe() string {
	switch {
	case k.By != "role":
		return fmt.Sprintf("%s `%s`", k.By, k.Value)
	case k.Name != nil:
		return fmt.Sprintf("role %s named `%s`", k.Value, *k.Name)
	}
	return "role " + k.Value
}

// Matches says whether an element of a native window is the one picked: a selector is an AutomationId and
// attribute filters.
func (k Pick) Matches(element Params) bool {
	field := func(key string) string { s, _ := element[key].(string); return s }
	switch k.By {
	case "text":
		return collapse(field("name")) == collapse(k.Value) || collapse(field("value")) == collapse(k.Value)
	case "role":
		return strings.EqualFold(field("role"), strings.TrimSpace(k.Value)) &&
			(k.Name == nil || collapse(field("name")) == collapse(*k.Name))
	}
	name, filters := parseSelector(k.Value)
	if name != "" && field("id") != name {
		return false
	}
	attrs, _ := element["attrs"].(Params)
	for _, f := range filters {
		got, ok := attrs[f[0]]
		if !ok && slices.Contains([]string{"name", "role", "value", "text"}, f[0]) {
			got = element[f[0]]
		}
		if got != f[1] {
			return false
		}
	}
	return true
}

var filterPattern = regexp.MustCompile(`^\[([A-Za-z_][A-Za-z0-9_.:-]*)=(?:"([^"]*)"|'([^']*)'|([^\]"'][^\]]*)?)\]`)

// parseSelector splits a selector into its name and the `[key=value]` filters that end it.
func parseSelector(s string) (string, [][2]string) {
	for i := range s {
		if s[i] != '[' {
			continue
		}
		rest := s[i:]
		var filters [][2]string
		for m := filterPattern.FindStringSubmatch(rest); m != nil; m = filterPattern.FindStringSubmatch(rest) {
			filters = append(filters, [2]string{m[1], m[2] + m[3] + strings.TrimSpace(m[4])})
			rest = rest[len(m[0]):]
		}
		if rest == "" {
			return s[:i], filters
		}
	}
	return s, nil
}

// CSSOf is the CSS a webview selector means: its filters as quoted attribute selectors.
func CSSOf(selector string) string {
	css, filters := parseSelector(selector)
	quote := strings.NewReplacer(`\`, `\\`, `"`, `\"`)
	for _, f := range filters {
		css += "[" + f[0] + `="` + quote.Replace(f[1]) + `"]`
	}
	return css
}

func collapse(s string) string { return strings.Join(strings.Fields(s), " ") }

func webElement(m DomMatch) Params {
	id, _ := m.Attr("id")
	element := Params{"id": id, "text": m.Text, "visible": m.Visible, "box": m.Bounds, "attrs": m.Attrs,
		"state": m.State, "truncated": m.Truncated}
	if m.Style != nil {
		element["style"] = m.Style
	}
	return element
}

// nativeElements is a native window's accessibility tree, flattened in document order.
func nativeElements(reply AxReply) []Params {
	shown := reply.Visible != nil && *reply.Visible
	found := []Params{}
	var walk func(node any)
	walk = func(node any) {
		n, ok := node.(map[string]any)
		if !ok {
			return
		}
		str := func(key string) string { s, _ := n[key].(string); return s }
		attrs := Params{}
		for _, line := range strings.Split(str("description"), "\n") {
			if key, value, ok := strings.Cut(line, "="); ok && strings.TrimSpace(key) != "" {
				attrs[strings.TrimSpace(key)] = strings.TrimRight(value, "\r")
			}
		}
		text := str("name")
		if text == "" {
			text = str("value")
		}
		flag := func(key string) any {
			if v := attrs[key]; v == "true" || v == "false" {
				return v == "true"
			}
			return nil
		}
		var value, box, rect any
		if s, ok := n["value"].(string); ok {
			value = s
		}
		x, y, w, h, boxed := boxOf(n["frame"])
		if boxed {
			box, rect = Params{"x": x, "y": y, "width": w, "height": h}, []any{x, y, w, h}
		}
		disabled := n["enabled"] == false
		found = append(found, Params{"id": str("identifier"), "node": n["id"], "role": str("role"), "name": str("name"),
			"text": text, "value": value, "visible": shown && boxed && w > 0 && h > 0,
			"enabled": !disabled, "disabled": disabled, "box": box, "rect": rect, "attrs": attrs, "truncated": false,
			"state": Params{"checked": flag("checked"), "focused": flag("focused"), "disabled": disabled, "value": value, "open": nil}})
		children, _ := n["children"].([]any)
		for _, c := range children {
			walk(c)
		}
	}
	walk(reply.Tree)
	return found
}

// NativeHits reads a native window and returns the elements picked, in document order.
func NativeHits(r PageReader, window string, at Pick) ([]Params, error) {
	reply, err := r.Ax(window, "")
	if err != nil {
		return nil, err
	}
	return slices.DeleteFunc(nativeElements(reply), func(e Params) bool { return !at.Matches(e) }), nil
}

// NativeTarget is what native input points at, with its element: the one match, by AutomationId when the
// selector is a plain one, else by the centre of its box. None or several is an error.
func NativeTarget(r PageReader, window string, at Pick) (NativePoint, Params, error) {
	var none NativePoint
	hits, err := NativeHits(r, window, at)
	switch {
	case err != nil:
		return none, nil, err
	case len(hits) == 0:
		return none, nil, fmt.Errorf("%s matched no element of native window `%s`", at.Describe(), window)
	case len(hits) > 1:
		return none, nil, fmt.Errorf("%s matched %d elements of native window `%s`; narrow it", at.Describe(), len(hits), window)
	}
	id, _ := hits[0]["id"].(string)
	if _, filters := parseSelector(at.Value); at.By == "selector" && len(filters) == 0 && id != "" {
		return NativeID(id), hits[0], nil
	}
	x, y, w, h, ok := boxOf(hits[0]["box"])
	if !ok || w <= 0 || h <= 0 {
		return none, nil, fmt.Errorf("%s has no box on screen", at.Describe())
	}
	return NativeAt(x+w/2, y+h/2), hits[0], nil
}

// boxOf reads {x|left, y|top, width|w, height|h}, [x,y,w,h], or an element with a `box`.
func boxOf(v any) (x, y, w, h float64, ok bool) {
	number := func(v any) (float64, bool) {
		switch n := v.(type) {
		case float64:
			return n, true
		case string:
			parsed, err := strconv.ParseFloat(strings.TrimSpace(n), 64)
			return parsed, err == nil
		}
		return 0, false
	}
	var four []any
	switch b := v.(type) {
	case []any:
		four = b
	case map[string]any:
		if inner := b["box"]; inner != nil {
			return boxOf(inner)
		}
		first := func(keys ...string) any {
			for _, k := range keys {
				if _, ok := number(b[k]); ok {
					return b[k]
				}
			}
			return nil
		}
		four = []any{first("x", "left"), first("y", "top"), first("width", "w"), first("height", "h")}
	}
	if len(four) != 4 {
		return
	}
	var out [4]float64
	for i, item := range four {
		if out[i], ok = number(item); !ok {
			return
		}
	}
	return out[0], out[1], out[2], out[3], true
}
