package e2e

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os/exec"
	"strings"
	"testing"
)

func SQLiteQuery(t testing.TB, db, query string) []map[string]any {
	t.Helper()
	rows, err := TrySQLiteQuery(db, query)
	if err != nil {
		t.Fatal(err)
	}
	return rows
}

func TrySQLiteQuery(db, query string) ([]map[string]any, error) {
	path, err := exec.LookPath("sqlite3")
	if err != nil {
		return nil, fmt.Errorf("the sqlite3 command-line tool is needed to read the %s database: %w", product.Name, err)
	}
	cmd := exec.Command(path, "-json", "-bail", "-cmd", ".timeout 30000", db, query)
	var stdout, stderr bytes.Buffer
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	if err := cmd.Run(); err != nil {
		return nil, fmt.Errorf("sqlite3 %q: %v: %s", query, err, stderr.String())
	}
	text := strings.TrimSpace(stdout.String())
	if text == "" {
		return nil, nil
	}
	var rows []map[string]any
	decoder := json.NewDecoder(strings.NewReader(text))
	decoder.UseNumber()
	if err := decoder.Decode(&rows); err != nil {
		return nil, fmt.Errorf("sqlite3 output is not JSON: %v", err)
	}
	return rows, nil
}

func SQLiteExec(t testing.TB, db, statements string) {
	t.Helper()
	path, err := exec.LookPath("sqlite3")
	if err != nil {
		t.Fatalf("the sqlite3 command-line tool is needed to change the %s database: %v", product.Name, err)
	}
	cmd := exec.Command(path, "-bail", "-cmd", ".timeout 30000", db)
	cmd.Stdin = strings.NewReader(statements)
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("sqlite3 exec: %v: %s", err, out)
	}
}

func SQLQuote(value string) string {
	return "'" + strings.ReplaceAll(value, "'", "''") + "'"
}

func AddFutureRows(t testing.TB, db, session string) int64 {
	t.Helper()
	rows := SQLiteQuery(t, db, "select max(seq) as last from events where session_id="+SQLQuote(session))
	Expect(t, len(rows) == 1, "no events for %s", session)
	last, err := rows[0]["last"].(json.Number).Int64()
	Expect(t, err == nil, "events.seq for %s is not a number: %v", session, rows[0]["last"])
	var sql strings.Builder
	sql.WriteString("begin;\n")
	for _, seq := range []int64{last + 1, last + 2} {
		payload, _ := json.Marshal(map[string]any{"$kind": "eventFromANewerBuild", "sessionId": session, "seq": seq, "text": "keep me"})
		fmt.Fprintf(&sql, "insert into events (session_id,seq,kind,payload_json,created_at) values (%s,%d,'eventFromANewerBuild',%s,'2026-11-05T00:00:00Z');\n",
			SQLQuote(session), seq, SQLQuote(string(payload)))
	}
	sql.WriteString("commit;\n")
	SQLiteExec(t, db, sql.String())
	return last
}
