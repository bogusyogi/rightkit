package ios

import (
	"bytes"
	"encoding/json"
	"image"
	"image/color"
	"image/png"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func phone(t *testing.T, id, tunnel string, ddi bool) Device {
	t.Helper()
	data, err := json.Marshal(map[string]any{
		"identifier":           id,
		"deviceProperties":     map[string]any{"name": "Phone", "ddiServicesAvailable": ddi},
		"connectionProperties": map[string]any{"tunnelState": tunnel},
	})
	if err != nil {
		t.Fatal(err)
	}
	var device Device
	if err := json.Unmarshal(data, &device); err != nil {
		t.Fatal(err)
	}
	return device
}

func TestReadinessFollowsTunnelAndDiskImage(t *testing.T) {
	if !phone(t, "A", "connected", true).Readiness().Ready {
		t.Error("connected phone is not ready")
	}
	if phone(t, "A", "unavailable", true).Readiness().Ready || phone(t, "A", "connected", false).Readiness().Ready {
		t.Error("unready phone is ready")
	}
	devices, err := ParseDevices([]byte(`{"result":{"devices":[{"identifier":"A","deviceProperties":{"name":"Phone","ddiServicesAvailable":true},"connectionProperties":{"tunnelState":"connected"}},{"name":"My Mac"}]}}`))
	if err != nil || len(devices) != 1 {
		t.Fatalf("devices=%d err=%v", len(devices), err)
	}
	if FindDevice(devices, "Phone") != &devices[0] || SelectOneDevice(devices) != "A" {
		t.Error("the one phone is not found and selected")
	}
	if got := SelectOneDevice([]Device{phone(t, "A", "disconnected", true)}); got != "not-ready" {
		t.Errorf("disconnected: %q", got)
	}
	if got := SelectOneDevice([]Device{phone(t, "A", "connected", true), phone(t, "B", "connected", true)}); got != "multiple" {
		t.Errorf("two phones: %q", got)
	}
}

func writePNG(t *testing.T, path string, darkRows int) {
	t.Helper()
	img := image.NewNRGBA(image.Rect(0, 0, 10, 100))
	for y := range 100 {
		for x := range 10 {
			v := uint8(255)
			if y < darkRows {
				v = 0
			}
			img.SetNRGBA(x, y, color.NRGBA{R: v, G: v, B: v, A: 255})
		}
	}
	var out bytes.Buffer
	if err := png.Encode(&out, img); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, out.Bytes(), 0o600); err != nil {
		t.Fatal(err)
	}
}

func TestEvidenceNeedsStatesSizesNoOverlayAndFreshness(t *testing.T) {
	dir := t.TempDir()
	writePNG(t, filepath.Join(dir, "ok.png"), 0)
	writePNG(t, filepath.Join(dir, "overlay.png"), 8)
	item := func(file string) []byte {
		return []byte(`{"screenshots":[{"state":"home","path":"` + file + `","width":10,"height":100,"timestamp":1000}]}`)
	}
	options := EvidenceOptions{RequiredStates: []string{"home"}, Dir: dir}
	if report := CheckScreenshotEvidence(item("ok.png"), options); !report.Passes {
		t.Fatal(report.Problems)
	}
	refused := func(evidence []byte, options EvidenceOptions, want string) {
		t.Helper()
		report := CheckScreenshotEvidence(evidence, options)
		if report.Passes || len(report.Problems) != 1 || !strings.Contains(report.Problems[0], want) {
			t.Errorf("want %q, got %v %v", want, report.Passes, report.Problems)
		}
	}
	refused(item("overlay.png"), options, "system overlay")
	refused(item("gone.png"), options, "not a readable PNG")
	refused(item("ok.png"), EvidenceOptions{RequiredStates: []string{"home", "settings"}, Dir: dir}, "settings")
	age, now := 1.0, 2000.0
	refused(item("ok.png"), EvidenceOptions{RequiredStates: []string{"home"}, Dir: dir, MaxAgeMinutes: &age, Now: &now}, "older than")
	refused([]byte(`{}`), options, "no screenshots list")
	refused([]byte(`{"screenshots":[]}`), EvidenceOptions{Dir: dir}, "no required screenshot states")
	refused(item("ok.png"), EvidenceOptions{Dir: dir}, "no required screenshot states")
}

func parsed(t *testing.T, text string) any {
	t.Helper()
	value, err := ParseJSON([]byte(text))
	if err != nil {
		t.Fatal(err)
	}
	return value
}

func TestSessionWithoutHealthyCaptureOrOutcomeFails(t *testing.T) {
	config, err := ParseShortcutE2EConfig(parsed(t, `{"bundleId":"b","appGroup":"g","processName":"p","shortcutName":"s","cancelUrl":"c","traceFile":"t","trace":{"started":"start","finished":["ready","failed"],"ready":"ready","failed":"failed","cancelled":"cancelled","emptyError":"empty","capture":{"event":"capture","require":{"ok":true},"positive":["frames"],"zero":["drops"]}}}`))
	if err != nil {
		t.Fatal(err)
	}
	judge := func(lines ...string) error {
		rows, _, err := parseTraceRows(strings.Join(lines, "\n"))
		if err != nil {
			t.Fatal(err)
		}
		_, _, err = judgeSession(rows, rows[0], config.Trace)
		return err
	}
	start := `{"event":"start","session_id":"1"}`
	good := `{"event":"capture","session_id":"1","ok":true,"frames":3}`
	ready := `{"event":"ready","session_id":"1"}`
	if err := judge(start, good, ready); err != nil {
		t.Fatal(err)
	}
	if err := judge(start, good, `{"event":"failed","session_id":"1","error":"empty"}`); err != nil {
		t.Fatal(err)
	}
	for _, rows := range [][]string{
		{start, ready},
		{start, `{"event":"capture","session_id":"1","ok":false,"frames":3}`, ready},
		{start, `{"event":"capture","session_id":"1","ok":true,"frames":0}`, ready},
		{start, `{"event":"capture","session_id":"1","ok":true,"frames":3,"drops":1}`, ready},
		{start, good},
		{start, good, `{"event":"cancelled","session_id":"1"}`},
		{start, good, `{"event":"failed","session_id":"1","error":"boom"}`},
		{start, good, `{"event":"ready","session_id":"2"}`},
	} {
		if judge(rows...) == nil {
			t.Errorf("passed: %v", rows)
		}
	}
}

func TestTraceSummaryGates(t *testing.T) {
	config, err := ParseTraceSummaryConfig(parsed(t, `{"title":"T","resultEvents":["done"],"successEvent":"done","localEnginePrefixes":["local-"],"coverage":{"flow":{"sameSession":["start","done"]}}}`))
	if err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(t.TempDir(), "trace.jsonl")
	rows := "cut}\n" + `{"event":"start","session_id":"1"}` + "\n" + `{"event":"done","session_id":"2","engine":"remote","total_ms":50,"chars":2}` + "\n"
	if err := os.WriteFile(path, []byte(rows), 0o600); err != nil {
		t.Fatal(err)
	}
	var out, errs bytes.Buffer
	code, err := SummarizeTrace(path, config, TraceGates{}, &out, &errs, time.Now())
	if code != 0 || err != nil || !strings.Contains(out.String(), "  flow: no\n") {
		t.Fatalf("code=%d err=%v out=%s", code, err, out.String())
	}
	limit, chars := 10.0, 3.0
	code, err = SummarizeTrace(path, config, TraceGates{Require: []string{"flow"}, MaxTranscriptionTotalMs: &limit,
		MinTranscriptionChars: &chars, RequireLocalModelEngine: true, MaxAgeMinutes: &limit}, &out, &errs, time.Now())
	if code != 1 || err != nil {
		t.Fatalf("code=%d err=%v", code, err)
	}
	for _, want := range []string{"no parseable timestamp", "total_ms exceeds 10", "chars below 3", "not a local model: remote", "Missing required coverage: flow"} {
		if !strings.Contains(errs.String(), want) {
			t.Errorf("missing %q in %s", want, errs.String())
		}
	}
	if code, _ = SummarizeTrace(path, config, TraceGates{Require: []string{"other"}}, &out, &errs, time.Now()); code != 2 {
		t.Errorf("unknown surface: %d", code)
	}
}

func TestPlistAndReceiptText(t *testing.T) {
	_, plist, err := shortcutPlist(parsed(t, `{"name":"A & B","appName":"App","bundleId":"com.example.app","teamId":"TEAM","clientVersion":"1","minimumClientVersion":900,"icon":{"glyph":1,"startColor":2},"types":["T"],"actions":[{"intent":"Do","id":"x"}]}`))
	if err != nil {
		t.Fatal(err)
	}
	for _, want := range []string{"<string>A &amp; B</string>", "<string>com.example.app.Do</string>", "<key>OpenWhenRun</key><false/>"} {
		if !strings.Contains(plist, want) {
			t.Errorf("missing %s", want)
		}
	}
	value := parsed(t, `{"b":1.5,"a":["<",{}]}`)
	if got := Stringify(value, "", false); got != `{"b":1.5,"a":["<",{}]}` {
		t.Error(got)
	}
	if got, want := Stringify(value, "  ", true), "{\n  \"a\": [\n    \"<\",\n    {}\n  ],\n  \"b\": 1.5\n}"; got != want {
		t.Error(got)
	}
}

func TestPositiveRefusesWhatNumberRefuses(t *testing.T) {
	for _, value := range []any{"inf", "infinity", "INFINITY", "nan", "0x1p4", "0x10", "1_000", "-1", "", 0.0, false, nil} {
		if above0(value) {
			t.Errorf("above zero: %#v", value)
		}
	}
	for _, value := range []any{"3", " 1.5e2 ", ".5", "Infinity", 2.0, true} {
		if !above0(value) {
			t.Errorf("not above zero: %#v", value)
		}
	}
}

func TestProcessListThatCannotBeReadIsAnError(t *testing.T) {
	list := func(entries string) []byte { return []byte(`{"result":{"runningProcesses":[` + entries + `]}}`) }
	pids, err := appProcesses(list(`{"executable":"/a/App.app/App","processIdentifier":7},{"processIdentifier":8}`), "p.json", "App")
	if err != nil || len(pids) != 1 || pids[0] != 7.0 {
		t.Fatalf("pids=%v err=%v", pids, err)
	}
	for _, data := range [][]byte{
		list(`{"executable":{"path":"/a/App.app/App"},"processIdentifier":7}`),
		list(`{"executable":7,"processIdentifier":7}`),
		list(`{"executable":"/a/App.app/App"}`),
		[]byte(`{"result":{}}`),
	} {
		if _, err := appProcesses(data, "p.json", "App"); err == nil {
			t.Errorf("passed: %s", data)
		}
	}
}
