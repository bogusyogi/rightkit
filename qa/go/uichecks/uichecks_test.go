package uichecks

import (
	"encoding/binary"
	"math"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

func tree(t *testing.T, files map[string]string) string {
	t.Helper()
	root := t.TempDir()
	for name, content := range files {
		file := filepath.Join(root, filepath.FromSlash(name))
		if err := os.MkdirAll(filepath.Dir(file), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(file, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	return root
}

func rules(v []Violation) []string {
	var out []string
	for _, x := range v {
		out = append(out, x.Rule)
	}
	return out
}

func expect(t *testing.T, name string, v []Violation, err error, want ...string) {
	t.Helper()
	if err != nil {
		t.Errorf("%s: %v", name, err)
		return
	}
	if !slices.Equal(rules(v), want) {
		t.Errorf("%s: want rules %v, got %s", name, want, Report(name, v))
	}
}

const (
	goodCSS      = "button:focus-visible { outline: 2px solid }\n"
	goodPrompt   = `<div role="alertdialog" aria-live="assertive" />`
	goodAnnounce = `<div aria-live="polite" />`
	goodSource   = "export const A = () => <p>ok</p>\n"
)

func TestA11yRules(t *testing.T) {
	cases := []struct {
		name, file, content string
		want                []string
		line                int
	}{
		{"clean", "src/a.tsx", goodSource, nil, 0},
		{"icon button", "src/a.tsx", "\n<button onClick={x}>\n  <Icon />\n</button>\n", []string{"icon-button-unnamed"}, 2},
		{"named icon button", "src/a.tsx", "<button aria-label=\"Close\">\n  <Icon />\n</button>\n", nil, 0},
		{"tabindex", "src/a.tsx", "\r\n<p tabIndex={2}>x</p>\r\n", []string{"positive-tabindex"}, 2},
		{"tabindex zero", "src/a.tsx", "<p tabIndex={0}>x</p>\n", nil, 0},
		{"click", "src/a.tsx", "<div\n  onClick={() => go()}\n>x</div>\n", []string{"click-without-keyboard"}, 1},
		{"click with keys", "src/a.tsx", "<div role=\"button\" onClick={go} onKeyDown={go}>x</div>\n", nil, 0},
		{"unlabelled input", "src/a.tsx", "<input placeholder=\"Name\" />\n", []string{"input-without-label"}, 1},
		{"wrapped input", "src/a.tsx", "<label>Name\n<input />\n</label>\n", nil, 0},
		{"outline", "src/a.tsx", "const s = 'outline: none'\n", []string{"focus-outline-suppressed"}, 1},
		{"outline replaced", "src/a.tsx", "const s = 'outline: none'\nconst f = 'focus-visible:ring'\n", nil, 0},
		{"silent prompt", "src/prompt.tsx", `<div role="alertdialog" />`, []string{"blocking-prompt-silent"}, 0},
		{"prompt role", "src/prompt.tsx", `<div aria-live="assertive" />`, []string{"blocking-prompt-role"}, 0},
		{"announcer", "src/announce.tsx", `<div />`, []string{"announcer-not-polite"}, 0},
		{"focus style", "src/index.css", "button { color: red }\n", []string{"missing-focus-visible"}, 0},
	}
	for _, c := range cases {
		files := map[string]string{"src/index.css": goodCSS, "src/prompt.tsx": goodPrompt, "src/announce.tsx": goodAnnounce, "src/a.tsx": goodSource}
		files[c.file] = c.content
		v, err := A11yContract(A11yOptions{AppRoot: tree(t, files), Announcer: "src/announce.tsx", BlockingPrompts: []string{"src/prompt.tsx"}})
		expect(t, c.name, v, err, c.want...)
		if len(v) == 1 && (v[0].Line != c.line || v[0].File != c.file) {
			t.Errorf("%s: want %s:%d, got %s:%d", c.name, c.file, c.line, v[0].File, v[0].Line)
		}
	}
}

func TestA11yMissingFiles(t *testing.T) {
	root := tree(t, map[string]string{"src/index.css": goodCSS, "src/a.tsx": goodSource})
	v, err := A11yContract(A11yOptions{AppRoot: root, Announcer: "src/announce.tsx", BlockingPrompts: []string{"src/prompt.tsx"}})
	expect(t, "missing", v, err, "missing-file", "missing-run-announcer")
	if _, err := A11yContract(A11yOptions{AppRoot: root, Announcer: "src/a.tsx", Sources: "lib/**/*.tsx"}); err == nil {
		t.Error("a pattern that matches nothing passed")
	}
	if _, err := A11yContract(A11yOptions{AppRoot: root, Announcer: "src/a.tsx", Stylesheet: "none.css"}); err == nil {
		t.Error("a missing stylesheet passed")
	}
}

func TestSourcePatternLeavesTestsOut(t *testing.T) {
	root := tree(t, map[string]string{"p/src/a.tsx": "", "p/src/deep/b.tsx": "", "p/src/a.test.tsx": "", "p/src/c.ts": ""})
	files, err := sourceFiles(root, "p/src/**/!(*.test).tsx")
	if err != nil {
		t.Fatal(err)
	}
	var got []string
	for _, file := range files {
		got = append(got, relative(root, file))
	}
	if want := []string{"p/src/a.tsx", "p/src/deep/b.tsx"}; !slices.Equal(got, want) {
		t.Errorf("want %v, got %v", want, got)
	}
}

func TestTargetSize(t *testing.T) {
	cases := []struct {
		name, content string
		want          []string
	}{
		{"small", "<button className=\"h-4 w-4\" />\n", []string{"pointer-target-too-small"}},
		{"role button", "<div\r\n  role=\"button\"\r\n  className={cn(\"md:size-[1rem]\")}\r\n/>\r\n", []string{"pointer-target-too-small"}},
		{"large", "<button className=\"h-6 w-6\" />\n", nil},
		{"padded", "<button className=\"box-content size-4 p-1\" />\n", nil},
		{"not interactive", "<div className=\"h-1 w-1\" />\n", nil},
		{"allowed", "{/* target-size-gate-allow: drag handle */}\n<button className=\"h-1 w-1\" />\n", nil},
		{"allowed without reason", "{/* target-size-gate-allow: */}\n<button className=\"h-1 w-1\" />\n", []string{"pointer-target-too-small"}},
	}
	for _, c := range cases {
		var reasons []string
		root := tree(t, map[string]string{"src/a.tsx": c.content})
		v, err := TargetSize(TargetSizeOptions{AppRoot: root, Allowed: func(x Violation) { reasons = append(reasons, x.Detail) }})
		expect(t, c.name, v, err, c.want...)
		if c.name == "allowed" && !slices.Equal(reasons, []string{"drag handle"}) {
			t.Errorf("allowed: reasons %q", reasons)
		}
	}
	if _, err := TargetSize(TargetSizeOptions{AppRoot: t.TempDir()}); err == nil {
		t.Error("a root without sources passed")
	}
}

const motionCSS = "@media (prefers-reduced-motion: reduce) {\n  *,\n  *::before,\n  *::after {\n    animation-duration: 0s;\n    animation-iteration-count: 1;\n    transition-duration: 0s;\n    scroll-behavior: auto;\n  }\n}\n"

func TestMotion(t *testing.T) {
	cases := []struct {
		name, css, source string
		want              []string
	}{
		{"clean", motionCSS, goodSource, nil},
		{"no block", "a {}\n", goodSource, []string{"missing-reduced-motion-block"}},
		{"no before", strings.Replace(motionCSS, "  *::before,\n", "", 1), goodSource, []string{"reduced-motion-selector-gap"}},
		{"no bare star", strings.Replace(motionCSS, "  *,\n", "", 1), goodSource, []string{"reduced-motion-selector-gap"}},
		{"no property", strings.Replace(motionCSS, "    scroll-behavior: auto;\n", "", 1), goodSource, []string{"reduced-motion-property-gap"}},
		{"inline", motionCSS, "<p style={{ transition: 'all 1s' }} />\n", []string{"inline-motion-style"}},
		{"inline still", motionCSS, "<p style={{ color: 'red' }} />\n", nil},
		{"inline allowed", motionCSS, "// motion-gate-allow: progress\n<p style={{ animation: a }} />\n", nil},
		{"loop", motionCSS, "function tick() {\n  setTimeout(tick, 16)\n}\n", []string{"setTimeout-animation-loop"}},
		{"arrow loop", motionCSS, "const tick = () => {\n  setTimeout(tick, 16)\n}\n", []string{"setTimeout-animation-loop"}},
		{"one timeout", motionCSS, "function tick() {\n  setTimeout(done, 16)\n}\n", nil},
	}
	for _, c := range cases {
		v, err := Motion(MotionOptions{AppRoot: tree(t, map[string]string{"src/index.css": c.css, "src/a.tsx": c.source})})
		expect(t, c.name, v, err, c.want...)
	}
	if _, err := Motion(MotionOptions{AppRoot: tree(t, map[string]string{"src/index.css": motionCSS})}); err == nil {
		t.Error("a root without sources passed")
	}
}

func TestContrastRatios(t *testing.T) {
	cases := []struct {
		foreground, background string
		want                   float64
	}{
		{"#000", "#fff", 21},
		{"#ffffff", "#ffffff", 1},
		{"#777777", "#ffffff", 4.48},
		{"#767676", "#ffffff", 4.54},
		{"rgb(0 0 0 / 0%)", "#fff", 1},
		{"color(srgb 0 0 0)", "rgba(255, 255, 255, 1)", 21},
	}
	for _, c := range cases {
		foreground, ok := parseCSSColor(c.foreground)
		if !ok {
			t.Errorf("cannot parse %s", c.foreground)
			continue
		}
		background, ok := parseCSSColor(c.background)
		if !ok {
			t.Errorf("cannot parse %s", c.background)
			continue
		}
		if got := contrastRatio(foreground, background); math.Abs(got-c.want) > 0.005 {
			t.Errorf("%s on %s: want %v, got %v", c.foreground, c.background, c.want, got)
		}
	}
}

func TestContrast(t *testing.T) {
	if _, ok := parseCSSColor("white"); ok {
		t.Error("a named colour was read")
	}
	css := "@theme {\n  --color-fg: #000000;\n  --color-bg: #ffffff;\n}\n:root[data-theme=\"dim\"] {\n  --color-fg: #eeeeee;\n}\n"
	root := tree(t, map[string]string{"a.css": css, "p.json": `{"sea":{"dark":{"--color-fg":"#ffffff"},"light":{}}}`})
	options := ContrastOptions{AppRoot: root, Stylesheet: "a.css", Pairs: []Pair{{What: "text", Foreground: "color-fg", Background: "color-bg", Floor: 4.5}}}
	v, err := Contrast(options)
	expect(t, "override", v, err, "contrast-below-floor")
	options.Palettes = "p.json"
	v, err = Contrast(options)
	expect(t, "palette", v, err, "contrast-below-floor", "contrast-below-floor")
	options.Palettes = ""
	options.AppRoot = tree(t, map[string]string{"a.css": "@theme {\n  --color-fg: #000000;\n  --color-bg: #ffffff;\n}\n"})
	v, err = Contrast(options)
	expect(t, "clean", v, err)
	options.Pairs[0].Background = "color-none"
	if _, err := Contrast(options); err == nil {
		t.Error("a pair that no theme defines passed")
	}
	options.Pairs[0].Background = "color-bg"
	options.Palettes = "p.json"
	for _, palettes := range []string{`null`, `{"sea":null}`, `{"sea":{"dark":null,"light":{}}}`, `{"sea":{"dark":{},"light":null}}`, `{"sea":{"dark":{}}}`} {
		options.AppRoot = tree(t, map[string]string{"a.css": css, "p.json": palettes})
		if _, err := Contrast(options); err == nil {
			t.Errorf("palettes %s passed", palettes)
		}
	}
}

func TestMarkup(t *testing.T) {
	root := tree(t, map[string]string{"a.tsx": "\n<div role=\"alert\">\n"})
	surface := func(file string, wanted ...string) []MarkupSurface {
		return []MarkupSurface{{File: file, Checks: []MarkupCheck{{AllOf: wanted, Rule: "errors-role", Detail: "no alert"}}}}
	}
	v, err := Markup(root, surface("a.tsx", `role="alert"`))
	expect(t, "clean", v, err)
	v, err = Markup(root, surface("a.tsx", `aria-live="assertive"`))
	expect(t, "absent", v, err, "errors-role")
	v, err = Markup(root, surface("a.tsx", "<div\nnot this"))
	expect(t, "first line", v, err, "errors-role")
	if len(v) == 1 && v[0].Line != 2 {
		t.Errorf("first line: want line 2, got %d", v[0].Line)
	}
	v, err = Markup(root, surface("b.tsx", "x"))
	expect(t, "missing", v, err, "missing-file", "errors-role")
	if _, err := Markup(root, surface("a.tsx")); err == nil {
		t.Error("a check without text passed")
	}
}

func gitIndex(version uint32, names []string) []byte {
	out := binary.BigEndian.AppendUint32([]byte("DIRC"), version)
	out = binary.BigEndian.AppendUint32(out, uint32(len(names)))
	previous := ""
	for _, name := range names {
		entry := make([]byte, 62)
		binary.BigEndian.PutUint32(entry[24:], 0o100644)
		binary.BigEndian.PutUint16(entry[60:], uint16(len(name)))
		if version == 4 {
			entry = append(entry, byte(len(previous)))
			entry = append(append(entry, name...), 0)
		} else {
			entry = append(entry, name...)
			entry = append(entry, make([]byte, 8-len(entry)%8)...)
		}
		previous = name
		out = append(out, entry...)
	}
	return append(out, make([]byte, 20)...)
}

func TestOrphanModules(t *testing.T) {
	files := map[string]string{
		"app/src/main.ts":       "import { a } from './a'\r\nconst b = () => import('./deep')\r\n",
		"app/src/a.ts":          "export const a = 1\n",
		"app/src/deep/index.ts": "export default 1\n",
		"app/src/lost.tsx":      "export const lost = 1\n",
		"app/src/types.d.ts":    "",
		"app/src/untracked.ts":  "",
	}
	tracked := []string{"app/src/a.ts", "app/src/deep/index.ts", "app/src/gone.ts", "app/src/lost.tsx", "app/src/main.ts", "app/src/types.d.ts"}
	for _, version := range []uint32{2, 4} {
		files[".git/index"] = string(gitIndex(version, tracked))
		options := OrphanOptions{Root: filepath.Join(tree(t, files), "app"), Entries: []string{"src/main.ts"}}
		got, err := OrphanModules(options)
		if err != nil {
			t.Fatal(err)
		}
		if got.Scanned != 5 || !slices.Equal(got.New, []string{"src/lost.tsx"}) || len(got.Known) != 0 || len(got.NowReachable) != 0 {
			t.Errorf("version %d: %+v", version, got)
		}
		options.Baseline = []string{"src/lost.tsx", "src/a.ts"}
		got, err = OrphanModules(options)
		if err != nil {
			t.Fatal(err)
		}
		if len(got.New) != 0 || !slices.Equal(got.Known, []string{"src/lost.tsx"}) || !slices.Equal(got.NowReachable, []string{"src/a.ts"}) {
			t.Errorf("version %d with baseline: %+v", version, got)
		}
		options.Entries = []string{"src/absent.ts"}
		if _, err := OrphanModules(options); err == nil {
			t.Error("a missing entry passed")
		}
	}
}
