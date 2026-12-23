package owner

import (
	"reflect"
	"testing"
)

type pageReading struct {
	dom DomReply
	ax  AxReply
}

func (r pageReading) Dom(Locator, bool, string) (DomReply, error) { return r.dom, nil }
func (r pageReading) Ax(string, string) (AxReply, error)          { return r.ax, nil }

func TestUIDomRefusesAStepItCannotRead(t *testing.T) {
	for want, p := range map[string]Params{
		"no driver here for ui_dom with `button`":   {"selector": "a", "button": "left"},
		"name one of selector, text or role":        {"selector": "a", "text": "b"},
		"ui_dom needs `selector`, `text` or `role`": {"name": "b"},
	} {
		if _, err := UIDom(pageReading{}, p); err == nil || err.Error() != want {
			t.Errorf("%v: got %v", p, err)
		}
	}
}

func TestUIDomPicksElementsOfANativeWindow(t *testing.T) {
	node := func(name, description string) map[string]any {
		return map[string]any{"identifier": "send", "role": "Button", "name": name, "description": description,
			"frame": []any{0.0, 0.0, 10.0, 20.0}}
	}
	page := pageReading{ax: AxReply{Tree: map[string]any{"children": []any{
		node("Send  now", "kind=main"), node("Send", "kind=other"),
	}}}}
	for _, one := range []struct {
		p               Params
		count, returned int
	}{
		{Params{"selector": "send"}, 2, 1},
		{Params{"selector": "send", "all": true}, 2, 2},
		{Params{"selector": "send[kind=other]"}, 1, 1},
		{Params{"text": "Send now"}, 1, 1},
		{Params{"role": "button", "name": "Send"}, 1, 1},
		{Params{"selector": "absent"}, 0, 0},
	} {
		one.p["target"] = "panel"
		got, err := UIDom(page, one.p)
		if err != nil {
			t.Fatal(err)
		}
		if got["count"] != one.count || len(got["elements"].([]Params)) != one.returned {
			t.Errorf("%v: got %v", one.p, got)
		}
	}
	for selector, want := range map[string]string{
		"absent": "selector `absent` matched no element of native window `panel`",
		"send":   "selector `send` matched 2 elements of native window `panel`; narrow it",
	} {
		if _, _, err := NativeTarget(page, "panel", Pick{By: "selector", Value: selector}); err == nil || err.Error() != want {
			t.Errorf("got %v", err)
		}
	}
}

func TestNativeTargetIsTheIDOfAPlainSelectorElseTheCentreOfTheBox(t *testing.T) {
	page := pageReading{ax: AxReply{Tree: map[string]any{"identifier": "send", "role": "Button", "name": "Send",
		"frame": []any{10.0, 20.0, 30.0, 40.0}}}}
	for _, one := range []struct {
		at   Pick
		want NativePoint
	}{
		{Pick{By: "selector", Value: "send"}, NativeID("send")},
		{Pick{By: "selector", Value: "send[name=Send]"}, NativeAt(25, 40)},
		{Pick{By: "text", Value: "Send"}, NativeAt(25, 40)},
	} {
		got, element, err := NativeTarget(page, "panel", one.at)
		if err != nil || !reflect.DeepEqual(got, one.want) || element["id"] != "send" {
			t.Errorf("%s: got %v of %v, %v", one.at.Describe(), got, element, err)
		}
	}
}

func TestUIDomReadsTheWebview(t *testing.T) {
	attrs := map[string]any{"id": "main"}
	reply := DomReply{Matches: []DomMatch{{Text: "Hello", Visible: true, Attrs: attrs}}}
	got, err := UIDom(pageReading{dom: reply}, Params{"selector": "body", "target": " webview "})
	want := Params{"target": "webview", "count": reply.Count, "elements": []any{Params{"id": "main", "text": "Hello",
		"visible": true, "box": nil, "attrs": attrs, "state": ElementState{}, "truncated": false}}}
	if err != nil || !reflect.DeepEqual(got, want) {
		t.Fatalf("got %v, %v", got, err)
	}
}

func TestASelectorsFiltersAreQuotedForCSS(t *testing.T) {
	for in, want := range map[string]string{
		`.card`:                  `.card`,
		`card[index=0]`:          `card[index="0"]`,
		`card[a='x"y'][b="c d"]`: `card[a="x\"y"][b="c d"]`,
		`li[data-x=1] > span`:    `li[data-x=1] > span`,
	} {
		if got := CSSOf(in); got != want {
			t.Errorf("%s: got %s", in, got)
		}
	}
}
