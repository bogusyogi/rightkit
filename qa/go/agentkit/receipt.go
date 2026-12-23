package agentkit

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"go/ast"
	"go/parser"
	"go/token"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
)

type orderedResults struct {
	names  []string
	values map[string]string
}

func (o *orderedResults) set(name, value string) {
	if _, seen := o.values[name]; !seen {
		o.names = append(o.names, name)
	}
	o.values[name] = value
}

func (o orderedResults) get(name string) string {
	return o.values[name]
}

var (
	logLine      = regexp.MustCompile(`^(PASS|FAIL|SKIP)\s+(\S+)`)
	goVerboseLog = regexp.MustCompile(`^--- (PASS|FAIL|SKIP): ([^\s/]+)`)
)

func ParseResults(path string) (orderedResults, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return orderedResults{}, err
	}
	out := orderedResults{values: map[string]string{}}
	for _, line := range strings.Split(string(data), "\n") {
		line = strings.TrimRight(line, "\r")
		if match := logLine.FindStringSubmatch(line); match != nil {
			out.set(match[2], match[1])
		} else if match := goVerboseLog.FindStringSubmatch(line); match != nil {
			out.set(match[2], match[1])
		}
	}
	return out, nil
}

var pythonDefinition = regexp.MustCompile(`(?m)^((?:@[^\n]*\n)+)def\s+(\w+)\s*\(`)

var (
	journeyDecorator  = regexp.MustCompile(`^@journey\s*(\(.*)?$`)
	disabledDecorator = regexp.MustCompile(`^@disabled_journey\s*\(`)
)

func PythonJourneysIn(source string) (all []string, disabled []string) {
	for _, match := range pythonDefinition.FindAllStringSubmatch(source, -1) {
		isJourney, isDisabled := false, false
		for _, line := range strings.Split(strings.TrimSpace(match[1]), "\n") {
			line = strings.TrimSpace(line)
			if journeyDecorator.MatchString(line) {
				isJourney = true
			}
			if disabledDecorator.MatchString(line) {
				isJourney, isDisabled = true, true
			}
		}
		if isJourney {
			all = append(all, match[2])
		}
		if isDisabled {
			disabled = append(disabled, match[2])
		}
	}
	return
}

func GoJourneysIn(directory string) (all []string, disabled []string) {
	files, _ := filepath.Glob(filepath.Join(directory, "*_test.go"))
	sort.Strings(files)
	for _, file := range files {
		tree, err := parser.ParseFile(token.NewFileSet(), file, nil, 0)
		if err != nil {
			continue
		}
		for _, declaration := range tree.Decls {
			function, ok := declaration.(*ast.FuncDecl)
			if !ok || function.Recv != nil || function.Body == nil || !isTestName(function.Name.Name) || !takesTestingT(function) {
				continue
			}
			all = append(all, function.Name.Name)
			if startsDisabled(function.Body) {
				disabled = append(disabled, function.Name.Name)
			}
		}
	}
	return
}

func isTestName(name string) bool {
	rest, found := strings.CutPrefix(name, "Test")
	if !found {
		return false
	}
	if rest == "" {
		return true
	}
	first := rest[0]
	return !(first >= 'a' && first <= 'z')
}

func takesTestingT(function *ast.FuncDecl) bool {
	params := function.Type.Params.List
	if len(params) != 1 {
		return false
	}
	star, ok := params[0].Type.(*ast.StarExpr)
	if !ok {
		return false
	}
	selector, ok := star.X.(*ast.SelectorExpr)
	if !ok {
		return false
	}
	return selector.Sel.Name == "T"
}

func startsDisabled(body *ast.BlockStmt) bool {
	if len(body.List) == 0 {
		return false
	}
	statement, ok := body.List[0].(*ast.ExprStmt)
	if !ok {
		return false
	}
	call, ok := statement.X.(*ast.CallExpr)
	if !ok {
		return false
	}
	selector, ok := call.Fun.(*ast.SelectorExpr)
	if !ok {
		return false
	}
	switch selector.Sel.Name {
	case "RequireThrowawayAccount", "Skip", "Skipf", "SkipNow":
		return true
	}
	return false
}

func laneJourneys(repo, lane string) (all []string, disabled []string) {
	if all, disabled = GoJourneysIn(repoPath(repo, product.JourneysDir, lane)); len(all) > 0 {
		return
	}
	data, err := os.ReadFile(repoPath(repo, fmt.Sprintf(product.PythonJourneys, lane)))
	if err != nil {
		return nil, nil
	}
	return PythonJourneysIn(string(data))
}

type Row struct {
	Journey        string `json:"journey"`
	Before         string `json:"before"`
	After          string `json:"after"`
	Proven         bool   `json:"proven"`
	Guard          bool   `json:"regression_guard"`
	RegisteredFail bool   `json:"registered_fail"`
	Unproven       bool   `json:"unproven"`
	Disabled       bool   `json:"disabled"`
	Label          string `json:"label,omitempty"`
}

func Classify(before, after string, guard bool) (proven, regressionGuard, unproven bool) {
	return before == "FAIL" && after == "PASS", guard && before == "PASS" && after == "PASS", after == "SKIP"
}

func BuildRows(names []string, before, after orderedResults, guards, register, disabled []string) []Row {
	var rows []Row
	for _, name := range names {
		b, a := before.get(name), after.get(name)
		if b == "" {
			b = "missing"
		}
		if a == "" {
			a = "missing"
		}
		proven, guard, unproven := Classify(b, a, contains(guards, name))
		row := Row{Journey: name, Before: b, After: a, Proven: proven, Guard: guard,
			RegisteredFail: a == "FAIL" && contains(register, name), Unproven: unproven, Disabled: contains(disabled, name)}
		if row.Disabled {
			row.Label = "disabled"
		}
		rows = append(rows, row)
	}
	return rows
}

func contains(list []string, item string) bool {
	for _, candidate := range list {
		if candidate == item {
			return true
		}
	}
	return false
}

func Blockers(rows []Row) []string {
	var out []string
	for _, row := range rows {
		if row.Disabled {
			continue
		}
		switch {
		case row.Unproven || row.After == "SKIP":
			out = append(out, fmt.Sprintf("journey %s: before=%s after=%s (unproven)", row.Journey, row.Before, row.After))
		case !(row.Proven || row.Guard || row.RegisteredFail):
			out = append(out, fmt.Sprintf("journey %s: before=%s after=%s", row.Journey, row.Before, row.After))
		}
	}
	return out
}

type ReceiptArgs struct {
	Wave, Lane                  string
	Before, After, Gate, Review string
	Base                        string
	Guards, Register            []string
}

type receiptGate struct {
	Log                string   `json:"log"`
	Summary            string   `json:"summary"`
	FailsOutsideRegist []string `json:"fails_outside_register"`
}

type receiptReview struct {
	File          string `json:"file"`
	Verdict       string `json:"verdict"`
	FixRoundAfter bool   `json:"fix_round_after"`
}

type receiptDocument struct {
	Wave       string        `json:"wave"`
	Lane       string        `json:"lane"`
	Roots      []string      `json:"roots"`
	DiffSHA256 string        `json:"diff_sha256"`
	DiffBytes  int           `json:"diff_bytes"`
	Untracked  []string      `json:"untracked"`
	Journeys   []Row         `json:"journeys"`
	Gate       receiptGate   `json:"gate"`
	Review     receiptReview `json:"review"`
	Mergeable  bool          `json:"mergeable"`
	Blockers   []string      `json:"blockers"`
}

func gitOutput(repo string, args ...string) []byte {
	cmd := exec.Command("git", args...)
	cmd.Dir = repo
	out, _ := cmd.Output()
	return out
}

var (
	reviewDone    = regexp.MustCompile(`REVIEW DONE \S+ verdict=(\S+)`)
	reviewVerdict = regexp.MustCompile(`## Verdict: ([A-Z ]+)`)
)

func lastMatch(pattern *regexp.Regexp, text string) (string, bool) {
	found := pattern.FindAllStringSubmatch(text, -1)
	if len(found) == 0 {
		return "", false
	}
	return found[len(found)-1][1], true
}

func jsonIndentOne(value any) []byte {
	encoded, _ := json.MarshalIndent(value, "", " ")
	return encoded
}

func Receipt(repo string, args ReceiptArgs, stdout io.Writer) (int, error) {
	rootsPath := promptsDir(repo, args.Wave, args.Lane+".roots")
	roots := []string{}
	if data, err := os.ReadFile(rootsPath); err == nil {
		roots = strings.Fields(string(data))
	}
	diff := gitOutput(repo, append([]string{"diff", args.Base, "--"}, roots...)...)
	untracked := strings.Fields(string(gitOutput(repo, append([]string{"ls-files", "--others", "--exclude-standard", "--"}, roots...)...)))
	if untracked == nil {
		untracked = []string{}
	}
	digest := sha256.New()
	digest.Write(diff)
	sorted := append([]string{}, untracked...)
	sort.Strings(sorted)
	for _, name := range sorted {
		content, err := os.ReadFile(filepath.Join(repo, name))
		if err != nil {
			return 1, err
		}
		digest.Write([]byte(name))
		digest.Write([]byte{0})
		digest.Write(content)
	}
	before, err := ParseResults(args.Before)
	if err != nil {
		return 1, err
	}
	after, err := ParseResults(args.After)
	if err != nil {
		return 1, err
	}
	gate, err := ParseResults(args.Gate)
	if err != nil {
		return 1, err
	}
	all, disabled := laneJourneys(repo, args.Lane)
	rows := BuildRows(all, before, after, args.Guards, args.Register, disabled)
	if rows == nil {
		rows = []Row{}
	}
	blockers := Blockers(rows)
	gateFails := []string{}
	for _, name := range gate.names {
		if gate.values[name] == "FAIL" && !contains(args.Register, name) {
			gateFails = append(gateFails, name)
		}
	}
	for _, name := range gateFails {
		blockers = append(blockers, "gate FAIL outside the register: "+name)
	}
	gateText, _ := os.ReadFile(args.Gate)
	summary := ""
	for _, line := range strings.Split(string(gateText), "\n") {
		if strings.Contains(line, "journeys passed") {
			summary = strings.TrimRight(line, "\r")
			break
		}
	}
	review := ""
	if data, err := os.ReadFile(args.Review); err == nil {
		review = string(data)
	}
	verdict, found := lastMatch(reviewDone, review)
	if !found {
		verdict, found = lastMatch(reviewVerdict, review)
	}
	if !found {
		verdict = "missing"
	}
	fixes, _ := filepath.Glob(lanesDir(repo, args.Wave, args.Lane+"-fix*", "result.json"))
	fixedAfterReview := len(fixes) > 0
	if verdict == "missing" || ((strings.HasPrefix(verdict, "CHANGES") || strings.Contains(verdict, "REQUEST")) && !fixedAfterReview) {
		blockers = append(blockers, fmt.Sprintf("review verdict %s with no fix round after it", verdict))
	}
	if data, err := os.ReadFile(lanesDir(repo, args.Wave, "roots-check.json")); err == nil {
		var check struct {
			Lanes map[string]struct {
				WritesOutside []struct {
					Path string `json:"path"`
				} `json:"writes_outside"`
			} `json:"lanes"`
		}
		if err := json.Unmarshal(data, &check); err != nil {
			return 1, err
		}
		for _, write := range check.Lanes[args.Lane].WritesOutside {
			blockers = append(blockers, "write outside roots: "+write.Path)
		}
	}
	if blockers == nil {
		blockers = []string{}
	}
	document := receiptDocument{Wave: args.Wave, Lane: args.Lane, Roots: roots, DiffSHA256: hex.EncodeToString(digest.Sum(nil)),
		DiffBytes: len(diff), Untracked: untracked, Journeys: rows,
		Gate:      receiptGate{Log: args.Gate, Summary: summary, FailsOutsideRegist: gateFails},
		Review:    receiptReview{File: args.Review, Verdict: verdict, FixRoundAfter: fixedAfterReview},
		Mergeable: len(blockers) == 0, Blockers: blockers}
	out := lanesDir(repo, args.Wave, "receipts", args.Lane+".json")
	if err := os.MkdirAll(filepath.Dir(out), 0o755); err != nil {
		return 1, err
	}
	if err := os.WriteFile(out, jsonIndentOne(document), 0o644); err != nil {
		return 1, err
	}
	status := "MERGEABLE"
	if len(blockers) > 0 {
		status = "BLOCKED"
	}
	proven := 0
	for _, row := range rows {
		if row.Proven {
			proven++
		}
	}
	fmt.Fprintf(stdout, "%s: %s (%d journeys, %d proven)", args.Lane, status, len(rows), proven)
	for _, blocker := range blockers {
		fmt.Fprintf(stdout, "\n  - %s", blocker)
	}
	fmt.Fprintln(stdout)
	if len(blockers) > 0 {
		return 1, nil
	}
	return 0, nil
}

func ReceiptMain(repo string, args []string, stdout, stderr io.Writer) int {
	spec := argSpec{values: map[string]bool{"--before": true, "--after": true, "--gate": true, "--review": true, "--base": true},
		multi: map[string]bool{"--guards": true, "--register": true}}
	parsedArgs, err := parseArguments(spec, args)
	if err == nil && len(parsedArgs.positional) != 2 {
		err = fmt.Errorf("the following arguments are required: wave, lane")
	}
	for _, name := range []string{"--before", "--after", "--gate", "--review"} {
		if err == nil && !parsedArgs.has(name) {
			err = fmt.Errorf("the following arguments are required: %s", name)
		}
	}
	if err != nil {
		fmt.Fprintf(stderr, "receipt: error: %v\n", err)
		return 2
	}
	base := "origin/main"
	if parsedArgs.has("--base") {
		base = parsedArgs.values["--base"]
	}
	code, err := Receipt(repo, ReceiptArgs{Wave: parsedArgs.positional[0], Lane: parsedArgs.positional[1],
		Before: parsedArgs.values["--before"], After: parsedArgs.values["--after"], Gate: parsedArgs.values["--gate"],
		Review: parsedArgs.values["--review"], Base: base, Guards: parsedArgs.lists["--guards"],
		Register: parsedArgs.lists["--register"]}, stdout)
	if err != nil {
		fmt.Fprintf(stderr, "receipt: %v\n", err)
	}
	return code
}
