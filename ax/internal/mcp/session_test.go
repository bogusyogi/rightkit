package mcp

import (
	"os"
	"runtime"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/ax/internal/fixture"
)

func TestMain(m *testing.M) {
	fixture.Dispatch()
	os.Exit(m.Run())
}

func open(t *testing.T, kind string, passEnv ...string) *Session {
	t.Helper()
	dir := t.TempDir()
	name := "fixture"
	if runtime.GOOS == "windows" {
		name += ".exe"
	}
	session, err := Open(Options{Command: fixture.Install(t, dir, name), Args: []string{fixture.Marker, "mcp-" + kind}, Cwd: dir, Timeout: 2 * time.Second, PassEnv: passEnv, MaxUnsolicited: 100})
	if err != nil {
		t.Fatalf("open %s: %v", kind, err)
	}
	t.Cleanup(func() { session.Close() })
	return session
}

func TestModernServerIsPagedToTheEnd(t *testing.T) {
	session := open(t, "good")
	if session.Initialize.Status != "pass" || session.Initialize.Era != "modern" || session.Initialize.ProtocolVersion != ModernProtocolVersion {
		t.Fatalf("initialize: %+v", session.Initialize)
	}
	if session.ToolsListError != nil || len(session.Tools) != 3 || len(session.ProtocolIssues) != 0 {
		t.Fatalf("tools %d, error %v, issues %v", len(session.Tools), session.ToolsListError, session.ProtocolIssues)
	}
	if !session.Tools[0].ReadOnly() || session.Tools[2].ReadOnly() {
		t.Fatal("readOnlyHint was not read from annotations")
	}
}

// A server that ignores the unknown discover request is started again and
// greeted with initialize.
func TestSilentLegacyServerIsRelaunched(t *testing.T) {
	session := open(t, "silent-legacy")
	if session.Initialize.Status != "pass" || session.Initialize.Era != "legacy" || len(session.Tools) != 3 {
		t.Fatalf("initialize %+v, tools %d, error %v", session.Initialize, len(session.Tools), session.ToolsListError)
	}
}

func TestUnsupportedModernVersionFails(t *testing.T) {
	session := open(t, "old-modern")
	if session.Initialize.Status != "fail" || session.Initialize.Era != "modern" || session.ToolsListError == nil {
		t.Fatalf("initialize %+v", session.Initialize)
	}
}

func TestUnreadListIsAnErrorNotAShorterList(t *testing.T) {
	for _, kind := range []string{"loop", "list-error"} {
		if session := open(t, kind); session.ToolsListError == nil {
			t.Errorf("%s: want a tools/list error", kind)
		}
	}
}

func TestMissingModernListFields(t *testing.T) {
	if session := open(t, "missing-fields"); len(session.ProtocolIssues) != 3 {
		t.Fatalf("issues: %v", session.ProtocolIssues)
	}
}

func TestServerThatExitsIsAnError(t *testing.T) {
	dir := t.TempDir()
	if session, err := Open(Options{Command: fixture.Install(t, dir, "fixture.exe"), Args: []string{fixture.Marker, "mcp-exit"}, Cwd: dir, Timeout: time.Second}); err == nil {
		session.Close()
		t.Fatal("want an error from a server that never answers")
	}
}

// The server sees an empty home directory and none of the parent's
// environment, unless the manifest names a variable in passEnv.
func TestEnvironmentIsScrubbed(t *testing.T) {
	t.Setenv("RIGHT_AX_TEST_SECRET", "s3cret")
	probe := func(session *Session) string {
		response, err := session.Call("env_probe", map[string]any{"text": "RIGHT_AX_TEST_SECRET"})
		if err != nil {
			t.Fatal(err)
		}
		result, _ := response["result"].(map[string]any)
		structured, _ := result["structuredContent"].(map[string]any)
		echo, _ := structured["echo"].(string)
		return echo
	}
	// On Windows the home holds the AppData folder childenv creates for APPDATA and LOCALAPPDATA, and nothing else.
	home := "homeEntries=0[]"
	if runtime.GOOS == "windows" {
		home = "homeEntries=1[AppData]"
	}
	if echo := probe(open(t, "env")); !strings.Contains(echo, "visible=false") || !strings.HasSuffix(echo, home) {
		t.Fatalf("the parent environment or home leaked: got %q, want a home of %s", echo, home)
	}
	if echo := probe(open(t, "env", "RIGHT_AX_TEST_SECRET")); !strings.Contains(echo, "visible=true value=s3cret") {
		t.Fatalf("passEnv did not pass the variable: %q", echo)
	}
}

func TestUnsolicitedMessagesAreBounded(t *testing.T) {
	session := open(t, "flood")
	kept := session.Unsolicited()
	// The fixture floods 2000 notifications before every tools/list page; the session keeps its bound and counts the rest.
	total := len(kept.Messages) + kept.DroppedCount
	if !kept.Truncated || len(kept.Messages) != 100 || total == 0 || total%2000 != 0 || len(session.Tools) != 3 {
		t.Fatalf("kept %d, dropped %d, truncated %t, tools %d", len(kept.Messages), kept.DroppedCount, kept.Truncated, len(session.Tools))
	}
}

func TestFindStackTraces(t *testing.T) {
	for _, text := range []string{
		"Error: boom\n    at handler (/srv/app.js:1:1)",
		"panic: nil map\n\ngoroutine 1 [running]:\nmain.main()",
		"Traceback (most recent call last):\n  File \"a.py\", line 1",
		"thread 'main' panicked at src/main.rs:2:5",
	} {
		if len(FindStackTraces(text)) == 0 {
			t.Errorf("no trace found in %q", text)
		}
	}
	if hits := FindStackTraces("the arguments were refused: text is required"); len(hits) != 0 {
		t.Errorf("a plain message is not a stack trace: %v", hits)
	}
}
