// Command faketool stands in for `gate`, `gh` or `gate-standard` in RightKit's own tests. It answers from a
// script (FAKETOOL_DIR/script.json), each entry at most once, and writes every call it gets to calls.log, so a
// test can say exactly which requests RightKit made, and that it made no others.
package main

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

type entry struct {
	Args   []string `json:"args"` // the call's first words
	Stdout string   `json:"stdout"`
	Stderr string   `json:"stderr"`
	Exit   int      `json:"exit"`
	Always bool     `json:"always"` // answers every matching call, not only one
}

func main() {
	dir := os.Getenv("FAKETOOL_DIR")
	args := os.Args[1:]
	log, _ := os.OpenFile(filepath.Join(dir, "calls.log"), os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o644)
	fmt.Fprintln(log, strings.Join(args, " "))
	log.Close()
	var script []entry
	raw, _ := os.ReadFile(filepath.Join(dir, "script.json"))
	_ = json.Unmarshal(raw, &script)
	for i, e := range script {
		used := filepath.Join(dir, fmt.Sprintf("used.%d", i))
		if _, err := os.Stat(used); (err == nil && !e.Always) || len(args) < len(e.Args) || strings.Join(args[:len(e.Args)], "\x00") != strings.Join(e.Args, "\x00") {
			continue
		}
		_ = os.WriteFile(used, nil, 0o644)
		fmt.Print(e.Stdout)
		fmt.Fprint(os.Stderr, e.Stderr)
		os.Exit(e.Exit)
	}
	fmt.Fprintf(os.Stderr, "faketool: no answer scripted for: %s\n", strings.Join(args, " "))
	os.Exit(97)
}
