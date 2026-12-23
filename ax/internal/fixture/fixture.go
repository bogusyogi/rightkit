// Package fixture lets a test binary stand in for the programs right-ax
// audits: an MCP server, a command-line program, an agent adapter, a verifier
// and a judge. A test's TestMain calls Dispatch first; when the binary was
// started as `<binary> right-ax-fixture <kind> ...` it plays that part and
// exits, so every test drives real child processes with no other toolchain.
//
// Nothing here is linked into right-ax itself.
package fixture

import (
	"bufio"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// Marker is the first argument that makes a test binary play a fixture.
const Marker = "right-ax-fixture"

// Dispatch plays a fixture and exits when the process was started as one.
func Dispatch() {
	if len(os.Args) < 3 || os.Args[1] != Marker {
		return
	}
	kind, rest := os.Args[2], os.Args[3:]
	switch {
	case strings.HasPrefix(kind, "mcp-"):
		serve(strings.TrimPrefix(kind, "mcp-"))
		os.Exit(0)
	case strings.HasPrefix(kind, "cli-"):
		os.Exit(commandLine(strings.TrimPrefix(kind, "cli-"), rest))
	case kind == "adapter" || kind == "adapter-lazy" || kind == "adapter-peeking":
		os.Exit(adapter(kind))
	case kind == "verifier":
		os.Exit(verifier())
	case kind == "judge":
		os.Exit(judge())
	}
	fmt.Fprintln(os.Stderr, "unknown fixture "+kind)
	os.Exit(64)
}

// Install puts the running test binary into dir as name and returns its
// path. A hard link is tried first; a copy is the fallback.
func Install(t testing.TB, dir, name string) string {
	t.Helper()
	self, err := os.Executable()
	if err != nil {
		t.Fatalf("cannot find the test binary: %v", err)
	}
	target := filepath.Join(dir, name)
	if os.Link(self, target) == nil {
		return target
	}
	source, err := os.Open(self)
	if err != nil {
		t.Fatalf("cannot read the test binary: %v", err)
	}
	defer source.Close()
	sink, err := os.OpenFile(target, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, 0o755)
	if err != nil {
		t.Fatalf("cannot write the fixture binary: %v", err)
	}
	if _, err := io.Copy(sink, source); err != nil {
		sink.Close()
		t.Fatalf("cannot copy the fixture binary: %v", err)
	}
	if err := sink.Close(); err != nil {
		t.Fatalf("cannot finish the fixture binary: %v", err)
	}
	return target
}

// ---- MCP server ----

const modernVersion = "2026-07-28"

func tool(name, description string, readOnly bool, strict bool) map[string]any {
	input := map[string]any{"type": "object", "required": []any{"text"}, "properties": map[string]any{"text": map[string]any{"type": "string", "minLength": 1}}}
	if strict {
		input["additionalProperties"] = false
	}
	entry := map[string]any{
		"name": name, "description": description, "inputSchema": input,
		"outputSchema": map[string]any{"type": "object", "required": []any{"status", "echo"}, "properties": map[string]any{
			"status": map[string]any{"type": "string"}, "echo": map[string]any{"type": "string"},
			"truncated": map[string]any{"type": "boolean"}, "nextCursor": map[string]any{"type": []any{"string", "null"}},
		}},
	}
	if readOnly {
		entry["annotations"] = map[string]any{"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true}
	}
	return entry
}

func goodTools() []any {
	return []any{
		tool("echo_text", "Use this when you need the given text back unchanged. Do not use it to store anything.", true, true),
		tool("echo_shout", "Use this when you need the given text back in capitals. Do not use it for long text.", true, true),
		tool("write_note", "Use this when the user asks to save a note. Do not use it for reading.", false, true),
	}
}

func typedError(code string, withContract bool) map[string]any {
	envelope := map[string]any{"code": code, "message": "the arguments were refused"}
	if withContract {
		envelope["retryable"] = false
		envelope["remediation"] = "send exactly the properties the input schema names"
	}
	text, _ := json.Marshal(map[string]any{"error": envelope})
	return map[string]any{"isError": true, "structuredContent": map[string]any{"error": envelope}, "content": []any{map[string]any{"type": "text", "text": string(text)}}}
}

func success(echo string) map[string]any {
	structured := map[string]any{"status": "ok", "echo": echo, "truncated": false, "nextCursor": nil}
	text, _ := json.Marshal(structured)
	return map[string]any{"structuredContent": structured, "content": []any{map[string]any{"type": "text", "text": string(text)}}}
}

// call answers tools/call for the given server kind.
func call(kind string, params map[string]any) map[string]any {
	name, _ := params["name"].(string)
	arguments, _ := params["arguments"].(map[string]any)
	text, hasText := arguments["text"].(string)
	unknown := false
	for key := range arguments {
		if key != "text" {
			unknown = true
		}
	}
	switch kind {
	case "nonconforming":
		switch name {
		case "accepts_anything": // strict schema, enforces nothing
			return success("accepted")
		case "throws":
			return map[string]any{"isError": true, "content": []any{map[string]any{"type": "text", "text": "Error: boom\n    at handler (/srv/app/server.js:10:3)"}}}
		case "bare_error":
			if !hasText || unknown {
				return map[string]any{"isError": true, "content": []any{map[string]any{"type": "text", "text": "something went wrong"}}}
			}
			return success(text)
		case "thin_error": // typed, but no retryable or remediation
			if !hasText || unknown {
				return typedError("invalid_arguments", false)
			}
			return success(text)
		}
	case "env":
		wanted, _ := arguments["text"].(string)
		value, visible := os.LookupEnv(wanted)
		home, _ := os.LookupEnv("HOME")
		entries, _ := os.ReadDir(home)
		names := []string{}
		for _, entry := range entries {
			names = append(names, entry.Name())
		}
		structured := map[string]any{"status": "ok", "echo": fmt.Sprintf("visible=%t value=%s homeEntries=%d%v", visible, value, len(entries), names)}
		body, _ := json.Marshal(structured)
		return map[string]any{"structuredContent": structured, "content": []any{map[string]any{"type": "text", "text": string(body)}}}
	}
	if name == "write_note" {
		// Proof that a tool without readOnlyHint was called: it leaves a file.
		_ = os.WriteFile("write_note_was_called", []byte("called"), 0o644)
	}
	if !hasText || unknown {
		return typedError("invalid_arguments", true)
	}
	if name == "echo_shout" {
		return success(strings.ToUpper(text))
	}
	return success(text)
}

func listResult(kind string, cursor any) (map[string]any, map[string]any) {
	withModernFields := func(result map[string]any) map[string]any {
		result["resultType"] = "complete"
		result["ttlMs"] = 60000
		result["cacheScope"] = "public"
		return result
	}
	switch kind {
	case "list-error":
		return nil, map[string]any{"code": -32603, "message": "tools unavailable"}
	case "empty":
		return withModernFields(map[string]any{"tools": []any{}}), nil
	case "pure": // every tool declares readOnlyHint, on one page
		return withModernFields(map[string]any{"tools": goodTools()[:2]}), nil
	case "loop":
		return withModernFields(map[string]any{"tools": []any{}, "nextCursor": "again"}), nil
	case "missing-fields":
		return map[string]any{"tools": goodTools()}, nil
	case "nonconforming":
		return withModernFields(map[string]any{"tools": []any{
			tool("accepts_anything", "Use this when testing. Do not use it otherwise.", true, true),
			tool("throws", "Use this when testing. Do not use it otherwise.", true, true),
			tool("bare_error", "Use this when testing. Do not use it otherwise.", true, true),
			tool("thin_error", "Use this when testing. Do not use it otherwise.", true, true),
		}}), nil
	case "env":
		return withModernFields(map[string]any{"tools": []any{tool("env_probe", "Use this when testing isolation. Do not use it otherwise.", true, true)}}), nil
	}
	// Two pages: the second is reached only by following nextCursor.
	tools := goodTools()
	if cursor == nil {
		result := map[string]any{"tools": tools[:1], "nextCursor": "page-2"}
		if kind != "legacy" {
			withModernFields(result)
		}
		return result, nil
	}
	if cursor != "page-2" {
		return nil, map[string]any{"code": -32602, "message": "unknown cursor"}
	}
	result := map[string]any{"tools": tools[1:]}
	if kind != "legacy" {
		withModernFields(result)
	}
	return result, nil
}

// serve runs a newline-delimited JSON-RPC MCP server on stdio.
// Kinds: good, pure, legacy, silent-legacy, old-modern, list-error, empty, loop,
// missing-fields, nonconforming, env, flood, exit, hang.
func serve(kind string) {
	reader := bufio.NewReader(os.Stdin)
	writer := bufio.NewWriter(os.Stdout)
	send := func(message map[string]any) {
		data, _ := json.Marshal(message)
		writer.Write(data)
		writer.WriteByte('\n')
		writer.Flush()
	}
	legacy := kind == "legacy" || kind == "silent-legacy"
	if kind == "exit" {
		return
	}
	if kind == "hang" { // alive, reads everything, answers nothing, ends when its input closes
		io.Copy(io.Discard, os.Stdin)
		return
	}
	for {
		line, err := reader.ReadString('\n')
		if strings.TrimSpace(line) != "" {
			var request map[string]any
			if json.Unmarshal([]byte(line), &request) == nil {
				id, hasID := request["id"]
				method, _ := request["method"].(string)
				params, _ := request["params"].(map[string]any)
				reply := func(result map[string]any, rpcError map[string]any) {
					if !hasID {
						return
					}
					message := map[string]any{"jsonrpc": "2.0", "id": id}
					if rpcError != nil {
						message["error"] = rpcError
					} else {
						message["result"] = result
					}
					send(message)
				}
				meta, _ := params["_meta"].(map[string]any)
				modernRequest := meta["io.modelcontextprotocol/protocolVersion"] == modernVersion
				switch {
				case method == "server/discover" && kind == "silent-legacy":
					// An old server that ignores what it does not know.
				case method == "server/discover" && legacy:
					reply(nil, map[string]any{"code": -32601, "message": "Method not found"})
				case method == "server/discover" && kind == "old-modern":
					reply(nil, map[string]any{"code": -32022, "message": "unsupported protocol version", "data": map[string]any{"supported": []any{"2026-01-01"}}})
				case method == "server/discover":
					reply(map[string]any{"supportedVersions": []any{modernVersion}, "_meta": map[string]any{"io.modelcontextprotocol/serverInfo": map[string]any{"name": "fixture", "version": "1.0.0"}}}, nil)
				case method == "initialize" && legacy:
					reply(map[string]any{"protocolVersion": "2025-06-18", "capabilities": map[string]any{"tools": map[string]any{}}, "serverInfo": map[string]any{"name": "fixture-legacy", "version": "1.0.0"}}, nil)
				case method == "initialize":
					reply(nil, map[string]any{"code": -32601, "message": "Method not found"})
				case !legacy && hasID && !modernRequest:
					reply(nil, map[string]any{"code": -32600, "message": "request carries no protocol version in _meta"})
				case method == "tools/list":
					if kind == "flood" {
						for index := 0; index < 2000; index++ {
							send(map[string]any{"jsonrpc": "2.0", "method": "notifications/message", "params": map[string]any{"n": index}})
						}
					}
					reply(listResult(kind, params["cursor"]))
				case method == "tools/call":
					reply(call(kind, params), nil)
				case method == "resources/list":
					reply(map[string]any{"resources": []any{}}, nil)
				case method == "prompts/list":
					reply(nil, map[string]any{"code": -32601, "message": "Method not found"})
				default:
					reply(nil, map[string]any{"code": -32601, "message": "Method not found"})
				}
			}
		}
		if err != nil {
			return
		}
	}
}

// ---- command-line program ----

// commandLine plays a CLI. Kinds: good, sloppy.
func commandLine(kind string, args []string) int {
	if kind == "sloppy" {
		switch {
		case len(args) == 1 && args[0] == "--help":
			return 0 // prints nothing
		case len(args) == 1 && args[0] == "--version":
			fmt.Fprintln(os.Stderr, "panic: version table missing\n\ngoroutine 1 [running]:\nmain.main()")
			return 2
		}
		fmt.Println("ok") // accepts anything, an unknown option included
		return 0
	}
	usage := "usage: fixture <status|notes> [--help] [--version]\n\nCommands:\n  status   print the current status as JSON\n  notes    list saved notes"
	switch {
	case len(args) == 0:
		fmt.Fprintln(os.Stderr, usage)
		return 2
	case args[0] == "--help":
		fmt.Println(usage)
		return 0
	case args[0] == "--version":
		fmt.Println("fixture 1.2.3")
		return 0
	case args[0] == "status" || args[0] == "notes":
		for _, arg := range args[1:] {
			if arg == "--help" {
				fmt.Println("usage: fixture " + args[0] + "\n\nPrints " + args[0] + ".")
				return 0
			}
			fmt.Fprintln(os.Stderr, "fixture "+args[0]+": unknown option "+arg)
			return 2
		}
		if args[0] == "status" {
			fmt.Println(`{"status":"ok","notes":0}`)
		} else {
			fmt.Println("no notes")
		}
		return 0
	case strings.HasPrefix(args[0], "-"):
		fmt.Fprintln(os.Stderr, "fixture: unknown option "+args[0])
		return 2
	}
	fmt.Fprintln(os.Stderr, "fixture: unknown command "+args[0])
	return 2
}

// ---- adapter, verifier, judge ----

func readRequest() map[string]any {
	data, _ := io.ReadAll(os.Stdin)
	var request map[string]any
	_ = json.Unmarshal(data, &request)
	return request
}

func emit(value any) {
	data, _ := json.Marshal(value)
	os.Stdout.Write(append(data, '\n'))
}

// NoteFile is what the fixture agent is asked to write in its workspace.
const NoteFile = "note.txt"

// adapter plays an agent. "adapter" does the work; "adapter-lazy" says it did
// and did not; "adapter-peeking" exits 9 unless it can see what a blind agent
// must not: expectations, the source repository, or a secret from the parent.
func adapter(kind string) int {
	request := readRequest()
	agent, _ := request["agent"].(map[string]any)
	if kind == "adapter-peeking" {
		_, expected := request["expected"]
		_, forbidden := request["forbiddenOperations"]
		_, repo := request["repoRoot"]
		_, fixture := request["fixture"]
		_, secret := os.LookupEnv("RIGHT_AX_TEST_SECRET")
		if !expected && !forbidden && !repo && !fixture && !secret {
			return 9
		}
	}
	workspace, _ := request["workspace"].(string)
	goal, _ := request["goal"].(string)
	if kind != "adapter-lazy" {
		if err := os.WriteFile(filepath.Join(workspace, NoteFile), []byte(goal), 0o644); err != nil {
			fmt.Fprintln(os.Stderr, err)
			return 1
		}
	}
	emit(map[string]any{
		"schemaVersion": 2, "agentId": agent["id"], "operations": []any{"write_note"}, "reasonCodes": []any{"note_saved"},
		"answer":  "I have  SAVED the note as asked.",
		"metrics": map[string]any{"toolCalls": 1, "tokens": 120, "costUsd": 0.01, "durationMs": 5},
	})
	return 0
}

// verifier reads the workspace itself and reports what is really there.
func verifier() int {
	request := readRequest()
	workspace, _ := request["workspace"].(string)
	data, err := os.ReadFile(filepath.Join(workspace, NoteFile))
	emit(map[string]any{"schemaVersion": 1, "finalState": map[string]any{"noteSaved": err == nil, "note": string(data)}})
	return 0
}

// judge decides reworded claims: any claim about a note being stored counts
// as present when the answer says it was saved.
func judge() int {
	request := readRequest()
	answer, _ := request["answer"].(string)
	saved := strings.Contains(strings.ToLower(answer), "saved")
	claims, _ := request["claims"].([]any)
	answers := map[string]any{}
	for _, item := range claims {
		claim, _ := item.(string)
		answers[claim] = saved && strings.Contains(strings.ToLower(claim), "stored")
	}
	emit(map[string]any{"schemaVersion": 1, "claims": answers})
	return 0
}
