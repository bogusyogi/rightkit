package rundb

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"
	"unicode/utf8"
)

// The test program is also the process that the tests start and kill.
func TestMain(m *testing.M) {
	switch os.Getenv("RUNDB_CHILD") {
	case "":
		os.Exit(m.Run())
	case "append":
		n, _ := strconv.Atoi(os.Getenv("RUNDB_COUNT"))
		for i := range n {
			r := event(os.Getenv("RUNDB_WRITER") + "-" + strconv.Itoa(i))
			r.Data = json.RawMessage(`"` + strings.Repeat(os.Getenv("RUNDB_WRITER")[:1], 100+i*37%7000) + `"`)
			if err := Append(os.Getenv("RUNDB_FILE"), r); err != nil {
				fmt.Fprintln(os.Stderr, err)
				os.Exit(1)
			}
		}
	case "wait":
		fmt.Println("ready")
		time.Sleep(time.Minute)
	}
	os.Exit(0)
}

func child(t *testing.T, job string, env ...string) *exec.Cmd {
	t.Helper()
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	c := exec.Command(exe)
	c.Env = append(append(os.Environ(), "RUNDB_CHILD="+job), env...)
	return c
}

func event(id string) Record {
	return Record{Schema: RecordVersion, Producer: "test", ProducerVersion: "1", EventID: id, Kind: "test.event", RunID: "run", Evidence: Observed}
}

func readAll(t *testing.T, path string, was Cursor) Tail {
	t.Helper()
	f, err := os.Open(path)
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	got, err := ReadTail(f, was)
	if err != nil {
		t.Fatal(err)
	}
	return got
}

func TestTwentyProcessesAppendToOneFileAndEveryRecordIsWhole(t *testing.T) {
	const writers, each = 20, 60
	file := filepath.Join(t.TempDir(), "day", "session.ndjson")
	var all []*exec.Cmd
	var says [writers]bytes.Buffer // one each: a buffer takes one writer at a time
	for w := range writers {
		c := child(t, "append", "RUNDB_FILE="+file, "RUNDB_COUNT="+strconv.Itoa(each), "RUNDB_WRITER="+string(rune('a'+w))+"w")
		c.Stderr = &says[w]
		if err := c.Start(); err != nil {
			t.Fatal(err)
		}
		all = append(all, c)
	}
	for w, c := range all {
		if err := c.Wait(); err != nil {
			t.Fatal(err, says[w].String())
		}
	}
	seen := map[string]bool{}
	for _, line := range readAll(t, file, Cursor{}).Lines {
		r, err := Decode(line.Text)
		if err != nil {
			t.Fatalf("a torn record at %d: %v", line.Offset, err)
		}
		var data string
		if err := json.Unmarshal(r.Data, &data); err != nil || strings.Trim(data, r.EventID[:1]) != "" {
			t.Fatalf("record %s holds the bytes of another", r.EventID)
		}
		if seen[r.EventID] {
			t.Fatalf("record %s is there twice", r.EventID)
		}
		seen[r.EventID] = true
	}
	if len(seen) != writers*each {
		t.Fatalf("%d records of %d", len(seen), writers*each)
	}
}

func TestATornRecordDoesNotTakeTheNextOneAlong(t *testing.T) {
	file := filepath.Join(t.TempDir(), "s.ndjson")
	whole, err := Encode(event("torn"))
	if err != nil {
		t.Fatal(err)
	}
	for cut := range len(whole) { // a writer killed after each number of bytes
		if err := os.WriteFile(file, whole[:cut], 0o600); err != nil {
			t.Fatal(err)
		}
		if err := Append(file, event("next")); err != nil {
			t.Fatal(err)
		}
		good, bad := 0, 0
		for _, line := range readAll(t, file, Cursor{}).Lines {
			if r, err := Decode(line.Text); err != nil {
				bad++
			} else if r.EventID == "next" {
				good++
			} else if cut < len(whole)-1 {
				t.Fatalf("cut at %d: half a record was read as whole", cut)
			}
		}
		if good != 1 || (bad == 1) != (cut > 1 && cut < len(whole)-1) {
			t.Fatalf("cut at %d: %d good, %d torn", cut, good, bad)
		}
	}
}

func TestARecordThatDoesNotFitOrIsNoneIsRefused(t *testing.T) {
	file := filepath.Join(t.TempDir(), "s.ndjson")
	r := event("long")
	r.Data = json.RawMessage(`"` + strings.Repeat("x", RecordLimit) + `"`)
	if err := Append(file, r); !errors.Is(err, ErrTooLong) {
		t.Fatal(err)
	}
	for name, spoil := range map[string]func(*Record){
		"no id":       func(r *Record) { r.EventID = "" },
		"no run":      func(r *Record) { r.RunID = "" },
		"no evidence": func(r *Record) { r.Evidence = "" },
		"no outcome":  func(r *Record) { r.Outcome = "fixed" },
		"newer":       func(r *Record) { r.Schema++ },
	} {
		r := event("x")
		spoil(&r)
		if err := Append(file, r); err == nil {
			t.Errorf("%s: it was written", name)
		}
	}
	if _, err := os.Stat(file); err == nil {
		t.Fatal("a refused record left a file")
	}
}

func TestTheTailOfAFile(t *testing.T) {
	file := filepath.Join(t.TempDir(), "log")
	write := func(text string) {
		t.Helper()
		if err := os.WriteFile(file, []byte(text), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	texts := func(got Tail) string {
		var all []string
		for _, l := range got.Lines {
			all = append(all, string(l.Text))
		}
		return strings.Join(all, ",")
	}
	write("on")
	got := readAll(t, file, Cursor{})
	if len(got.Lines) != 0 || got.Rest != 2 || got.Cursor != (Cursor{}) {
		t.Fatalf("a first line still being written: %+v", got)
	}
	write("one\n\ntwo\nthr")
	got = readAll(t, file, Cursor{})
	if texts(got) != "one,two" || got.Rest != 3 || got.Lines[1].Offset != 5 || got.Rotated {
		t.Fatalf("%+v", got)
	}
	if again := readAll(t, file, got.Cursor); len(again.Lines) != 0 || again.Cursor != got.Cursor {
		t.Fatalf("the same file read again: %+v", again)
	}
	write("one\n\ntwo\nthree\nfour\n")
	next := readAll(t, file, got.Cursor)
	if texts(next) != "three,four" || next.Rest != 0 || next.Cursor.Generation != 1 {
		t.Fatalf("%+v", next)
	}
	for name, text := range map[string]string{
		"it is smaller":              "one\n",
		"it begins otherwise":        "uno\n\ntwo\nthree\nfour\nfive\n",
		"it was cut and grew beyond": "one\n\nTWO\nTHREE\nFOUR\nfive\nsix\n",
	} {
		write(text)
		if other := readAll(t, file, next.Cursor); !other.Rotated || other.Cursor.Generation != 2 || other.Lines[0].Offset != 0 {
			t.Errorf("%s: %+v", name, other)
		}
	}
}

func TestATailIsReadInParts(t *testing.T) {
	file := filepath.Join(t.TempDir(), "log")
	if err := os.WriteFile(file, []byte(strings.Repeat("0123456789\n", 50)), 0o600); err != nil {
		t.Fatal(err)
	}
	f, err := os.Open(file)
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	lines, was := 0, Cursor{}
	for more := true; more; {
		got, err := readTail(f, was, 100)
		if err != nil {
			t.Fatal(err)
		}
		lines, was, more = lines+len(got.Lines), got.Cursor, got.More
	}
	if lines != 50 || was.Generation != 1 {
		t.Fatal(lines, was)
	}
	if _, err := readTail(f, Cursor{}, 5); err == nil {
		t.Fatal("a line that is too long was passed over in silence")
	}
}

func TestTheFileOfASession(t *testing.T) {
	j := Journal{Dir: t.TempDir()}
	at := time.Date(2026, 12, 25, 23, 30, 0, 0, time.FixedZone("west", -5*3600))
	if got := j.File("9a7c-1", at); got != filepath.Join(j.Dir, "2026-12-26", "9a7c-1.ndjson") {
		t.Fatal(got)
	}
	seen := map[string]bool{}
	for _, session := range []string{"", "cli", "CON", "a/../../b", "a:b", "x y", "über", strings.Repeat("a", 200)} {
		got := j.File(session, at)
		if rel, err := filepath.Rel(j.Dir, got); err != nil || filepath.Dir(rel) != "2026-12-26" || seen[got] {
			t.Errorf("%q gives %s", session, got)
		}
		seen[got] = true
		if err := Append(got, event("e")); err != nil {
			t.Error(err)
		}
	}
	files, err := j.Files()
	if err != nil || len(files) != len(seen) {
		t.Fatal(files, err)
	}
}

func TestNoSecretArgumentOrAccountIsKept(t *testing.T) {
	const s = "Sup3rS3cretValue42"
	for _, text := range []string{
		"token: " + s, `"password": "` + s + `"`, "api_key=" + s, "Authorization: Bearer " + s, "bearer " + s,
		"https://user:" + s + "@host/x", "https://host/x?sig=" + s, "MY_VAR=" + s, "ghp_" + s + s, "sk-" + s,
		"command failed: deploy --key " + s, "$ deploy " + s, "Command line: x " + s,
		"Authorization: token " + s, "https://user:p@" + s + "@host/x", "--password " + s, `run -api-key "` + s + `"`,
		`C:\Users\John ` + s + `\x`, `C:\Users\John ` + s, `C:\Users\John ` + s + ": denied", "key wJ4rXUtn3FEMI/K7MD9NG/" + s,
		"/Users/" + s + "/x", "/home/" + s + "/x", `C:\Users\` + s + `\x`, `C:\\Users\\` + s + `\\x`,
	} {
		if got := Redact(text); strings.Contains(got, s) {
			t.Errorf("%q became %q", text, got)
		}
		if got := SignatureOf(text); strings.Contains(got, s) {
			t.Errorf("%q has the signature %q", text, got)
		}
	}
	long := strings.Repeat("é", ExcerptLimit) + " token=" + s
	if got := Excerpt(long); len(got) > ExcerptLimit || !utf8.ValidString(got) {
		t.Fatal(len(got))
	}
	// Cut first, the address would lose the @ that shows its password.
	if got := Excerpt(strings.Repeat("a ", ExcerptLimit/2-10) + "https://me:" + s + "@host"); strings.Contains(got, s[:4]) {
		t.Fatal(got[len(got)-40:])
	}
}

func TestEveryKnownShapeOfASecretGoes(t *testing.T) {
	const s = "a1B2c3D4e5F6g7H8i9J0"
	body := strings.Repeat("MIIEvQIBADANBgkqhkiG9w0BAQEFAASC\n", 3)
	for name, c := range map[string][2]string{ // the text, and what must not stay of it
		"google key":              {"AIza" + "Sy" + s + s[:13], s[:13]},
		"google client secret":    {"GOCSPX-" + s, s},
		"google token":            {"ya29." + s, s},
		"stripe secret key":       {"sk_" + "live_" + s, s},
		"stripe restricted key":   {"rk_" + "live_" + s, s},
		"stripe test key":         {"sk_" + "test_" + s, s},
		"stripe webhook":          {"whsec_" + s, s},
		"gitlab":                  {"glpat-" + s, s},
		"gitlab with dots":        {"glpat-" + s + ".01.abc123", "abc123"},
		"gitlab runner":           {"glrt-" + s, s},
		"hugging face":            {"hf_" + s, s},
		"aws key":                 {"AKIA" + "ABCDEFGHIJKLMNOP", "ABCDEFGH"},
		"aws temporary key":       {"ASIA" + "ABCDEFGHIJKLMNOP", "ABCDEFGH"},
		"slack app":               {"xapp-1-" + s, s},
		"sendgrid":                {"SG." + s + "." + s, s},
		"pem":                     {"-----BEGIN PRIVATE KEY-----\n" + body + "Qx7=\n-----END PRIVATE KEY-----", "Qx7="},
		"pem, one line":           {strings.ReplaceAll("-----BEGIN RSA PRIVATE KEY-----\n"+body+"Qx7=\n-----END RSA PRIVATE KEY-----", "\n", `\n`), "Qx7="},
		"pem without its end":     {"-----BEGIN EC PRIVATE KEY-----\n" + body + "Qx7=\n", "Qx7="},
		"pem without its start":   {body + "Qx7=\n-----END PRIVATE KEY-----", "Qx7="},
		"escaped json":            {`{\"password\":\"x7q\",\"n\":1}`, "x7q"},
		"json escaped twice":      {`{\\\"password\\\":\\\"x7q\\\"}`, "x7q"},
		"json with a space":       {`{\"password\": \"ab x7q\"}`, "x7q"},
		"a quote in the value":    {`{"password":"ab\"cd x7q"}`, "x7q"},
		"an escaped quote in it":  {`{\"password\":\"ab\\\"cd x7q\"}`, "x7q"},
		"a value cut off":         {`{"password":"ab x7q`, "x7q"},
		"a flag in a list":        {`["--password","ab x7q"]`, "x7q"},
		"a flag in a quoted list": {`["--password" "ab x7q"]`, "x7q"},
	} {
		for _, text := range []string{c[0], "it said " + c[0] + " and ended", `it said:\n` + c[0]} {
			for _, got := range []string{Redact(text), SignatureOf(text), Excerpt(text)} {
				if strings.Contains(got, c[1]) {
					t.Errorf("%s: %q became %q", name, text, got)
				}
			}
		}
	}
}

func TestWhatIsNoSecretStays(t *testing.T) {
	for _, text := range []string{
		"open crates/rightkit-agent-server/src/api2/routes_handlers: denied",
		"D:/Work/ClaudeProfiles/RightKitSwift2/Sources/RightKitDiagnostics/Report",
		"database is locked after 20 ms",
		`{\"name\":\"stop\",\"count\":3}`,
		"task_test_something_longer and risk-assessment-of-the-hooks",
		"hf_hub_download_to_folder: the disk is full",
	} {
		if got := Redact(text); got != text {
			t.Errorf("%q became %q", text, got)
		}
	}
}

func TestOneFaultHasOneSignature(t *testing.T) {
	for _, same := range [][2]string{
		{`open D:\a\b\state.db: locked after 20 ms`, `open D:\c\state.db: locked after 3 ms`},
		{"/tmp/x1/hook.go:12: bad 0xdeadbeef", "/var/y/hook.go:99: bad 0xcafebabe"},
	} {
		if a, b := SignatureOf(same[0]), SignatureOf(same[1]); a != b || a == "" {
			t.Errorf("%q and %q", a, b)
		}
	}
	if SignatureOf("disk is full") == SignatureOf("database is locked") {
		t.Error("two faults have one signature")
	}
}

func TestOnlyProgramAndSubcommandAreNamed(t *testing.T) {
	for want, words := range map[string][]string{
		"":         nil,
		"go test":  {"/usr/local/go/bin/go", "test", "./secret"},
		"git push": {`C:\Program Files\Git\git.exe`, "push", "https://u:p@h"},
		"curl":     {"curl", "https://h/?k=v"},
		"git":      {"git", "-C", "x"},
		"other":    {"$(cat secret)"},
	} {
		if got := CommandName(words); got != want {
			t.Errorf("%q: %q", words, got)
		}
	}
}

func TestOutcomesAndIDs(t *testing.T) {
	for word, want := range map[string]string{"pass": Pass, "timeout": Timeout, "": Unknown, "ok": Unknown, "interrupted": Unknown} {
		if got := OutcomeOf(word); got != want {
			t.Errorf("%q is %q", word, got)
		}
	}
	if NewID() == NewID() || len(NewID()) != 32 {
		t.Error("ids are not random")
	}
	first := NewID()
	time.Sleep(20 * time.Millisecond) // longer than a step of any system's clock
	if second := NewID(); first >= second {
		t.Errorf("a later id %s stands before %s", second, first)
	}
	if ImportedID("a", "b", "c", "1", "2") != ImportedID("a", "b", "c", "1", "2") || ImportedID("a", "bc", "", "1", "2") == ImportedID("a", "b", "c", "1", "2") {
		t.Error("an imported id does not stand for its place")
	}
}

func TestAProcessIsRunningThenGone(t *testing.T) {
	c := child(t, "wait")
	out, err := c.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := c.Start(); err != nil {
		t.Fatal(err)
	}
	if _, err := out.Read(make([]byte, 5)); err != nil {
		t.Fatal(err)
	}
	pid := c.Process.Pid
	start := ProcessStart(pid)
	if start == 0 || StateOf(pid, start) != ProcessRunning {
		t.Fatal("a running process is not seen", start)
	}
	if StateOf(pid, start+1) != ProcessGone || StateOf(pid, 0) != ProcessUnknown || StateOf(0, 0) != ProcessUnknown {
		t.Fatal("another process with the same number is taken for the one that was asked for")
	}
	_ = c.Process.Kill()
	_ = c.Wait()
	if StateOf(pid, start) != ProcessGone {
		t.Fatal("a killed process is not gone")
	}
}
