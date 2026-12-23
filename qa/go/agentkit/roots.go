package agentkit

import (
	"bufio"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"sort"
	"strings"
)

var writerTools = map[string]bool{"write_file": true, "edit_file": true, "multi_edit": true, "apply_patch": true, "undo_edit": true}

func inside(path string, roots []string) bool {
	for _, root := range roots {
		trimmed := strings.TrimRight(root, "/")
		if path == trimmed {
			return true
		}
		if strings.HasSuffix(root, "/") && strings.HasPrefix(path, root) {
			return true
		}
		if strings.HasPrefix(root, product.ReportsPrefix) && strings.HasSuffix(root, ".md") && strings.HasPrefix(path, strings.TrimSuffix(root, ".md")+"-") {
			return true
		}
	}
	return false
}

func resolveLoose(path string) string {
	cleaned := filepath.Clean(path)
	existing, rest := cleaned, ""
	for {
		if resolved, err := filepath.EvalSymlinks(existing); err == nil {
			return filepath.Join(resolved, rest)
		}
		parent := filepath.Dir(existing)
		if parent == existing {
			return cleaned
		}
		rest = filepath.Join(filepath.Base(existing), rest)
		existing = parent
	}
}

func relativeToRepo(repo, path string) (string, bool) {
	path = strings.TrimSpace(path)
	if strings.HasPrefix(path, "/") {
		relative, err := filepath.Rel(repo, resolveLoose(path))
		if err != nil || relative == ".." || strings.HasPrefix(relative, ".."+string(filepath.Separator)) {
			return path, false
		}
		return filepath.ToSlash(relative), true
	}
	return filepath.ToSlash(filepath.Clean(path)), true
}

type RootsWrite struct {
	Stream string `json:"stream"`
	Tool   string `json:"tool"`
	Path   string `json:"path"`
}

type RootsLane struct {
	Roots         []string     `json:"roots"`
	WritesOutside []RootsWrite `json:"writes_outside"`
}

type RootsReport struct {
	Wave         string               `json:"wave"`
	Lanes        map[string]RootsLane `json:"lanes"`
	TreeOutside  []string             `json:"tree_outside"`
	OwnerChanges []string             `json:"owner_changes"`
}

func RootsCheck(repo, wave, base string, stdout io.Writer) (int, error) {
	if resolved, err := filepath.EvalSymlinks(repo); err == nil {
		repo = resolved
	}
	promptDir := promptsDir(repo, wave)
	evidence := lanesDir(repo, wave)
	rootFiles, _ := filepath.Glob(filepath.Join(promptDir, "*.roots"))
	sort.Strings(rootFiles)
	lanes := map[string][]string{}
	var laneNames []string
	for _, file := range rootFiles {
		data, err := os.ReadFile(file)
		if err != nil {
			return 1, err
		}
		name := strings.TrimSuffix(filepath.Base(file), ".roots")
		lanes[name] = strings.Fields(string(data))
		laneNames = append(laneNames, name)
	}
	report := RootsReport{Wave: wave, Lanes: map[string]RootsLane{}, TreeOutside: []string{}, OwnerChanges: []string{}}
	for _, lane := range laneNames {
		roots := lanes[lane]
		bad := []RootsWrite{}
		streams, _ := filepath.Glob(filepath.Join(evidence, lane+"*", "stream.jsonl"))
		sortByParts(streams)
		for _, stream := range streams {
			handle, err := os.Open(stream)
			if err != nil {
				return 1, err
			}
			reader := bufio.NewReaderSize(handle, 1<<20)
			for {
				line, readErr := reader.ReadString('\n')
				bad = append(bad, outsideWrites(repo, evidence, stream, line, roots)...)
				if readErr != nil {
					break
				}
			}
			handle.Close()
		}
		report.Lanes[lane] = RootsLane{Roots: roots, WritesOutside: bad}
	}
	diff := strings.Fields(string(gitOutput(repo, "diff", "--name-only", base)))
	fresh := strings.Fields(string(gitOutput(repo, "ls-files", "--others", "--exclude-standard")))
	var allRoots []string
	for _, lane := range laneNames {
		allRoots = append(allRoots, lanes[lane]...)
	}
	owner := map[string]bool{}
	if data, err := os.ReadFile(repoPath(repo, product.OwnerChanges)); err == nil {
		for _, line := range strings.Split(string(data), "\n") {
			if strings.TrimSpace(line) != "" && !strings.HasPrefix(line, "#") {
				owner[strings.Fields(line)[0]] = true
			}
		}
	}
	for _, path := range append(append([]string{}, diff...), fresh...) {
		if owner[path] {
			report.OwnerChanges = append(report.OwnerChanges, path)
		}
		harness := false
		for _, prefix := range product.HarnessPrefixes {
			if strings.HasPrefix(path, prefix) {
				harness = true
			}
		}
		if !inside(path, allRoots) && !harness && !owner[path] {
			report.TreeOutside = append(report.TreeOutside, path)
		}
	}
	outside := len(report.TreeOutside)
	for _, lane := range report.Lanes {
		outside += len(lane.WritesOutside)
	}
	out := filepath.Join(evidence, "roots-check.json")
	if err := os.MkdirAll(evidence, 0o755); err != nil {
		return 1, err
	}
	if err := os.WriteFile(out, jsonIndentOne(report), 0o644); err != nil {
		return 1, err
	}
	relative, _ := filepath.Rel(repo, out)
	fmt.Fprintf(stdout, "roots check %s: %d outside (%s)\n", wave, outside, filepath.ToSlash(relative))
	if outside > 0 {
		return 1, nil
	}
	return 0, nil
}

func outsideWrites(repo, evidence, stream, line string, roots []string) []RootsWrite {
	var event struct {
		Event string `json:"event"`
		Data  struct {
			Call struct {
				Name          string `json:"name"`
				ArgumentsJSON string `json:"argumentsJson"`
			} `json:"call"`
		} `json:"data"`
	}
	if json.Unmarshal([]byte(line), &event) != nil || event.Event != "toolCallStarted" {
		return nil
	}
	call := event.Data.Call
	if !writerTools[call.Name] {
		return nil
	}
	arguments := map[string]any{}
	argumentsText := call.ArgumentsJSON
	if argumentsText == "" {
		argumentsText = "{}"
	}
	json.Unmarshal([]byte(argumentsText), &arguments)
	var bad []RootsWrite
	for _, key := range []string{"path", "file_path"} {
		text, isString := arguments[key].(string)
		if !isString {
			continue
		}
		path, _ := relativeToRepo(repo, text)
		if !inside(path, roots) {
			relativeStream, _ := filepath.Rel(repo, stream)
			bad = append(bad, RootsWrite{Stream: filepath.ToSlash(relativeStream), Tool: call.Name, Path: path})
		}
	}
	return bad
}

func RootsMain(repo string, args []string, stdout, stderr io.Writer) int {
	parsedArgs, err := parseArguments(argSpec{values: map[string]bool{"--base": true}}, args)
	if err == nil && len(parsedArgs.positional) != 1 {
		err = fmt.Errorf("the following arguments are required: wave")
	}
	if err != nil {
		fmt.Fprintf(stderr, "roots_check: error: %v\n", err)
		return 2
	}
	base := "origin/main"
	if parsedArgs.has("--base") {
		base = parsedArgs.values["--base"]
	}
	code, err := RootsCheck(repo, parsedArgs.positional[0], base, stdout)
	if err != nil {
		fmt.Fprintf(stderr, "roots_check: %v\n", err)
	}
	return code
}

func sortByParts(paths []string) {
	sort.Slice(paths, func(i, j int) bool {
		left, right := strings.Split(paths[i], string(filepath.Separator)), strings.Split(paths[j], string(filepath.Separator))
		for k := 0; k < len(left) && k < len(right); k++ {
			if left[k] != right[k] {
				return left[k] < right[k]
			}
		}
		return len(left) < len(right)
	})
}
