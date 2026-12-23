package stepplugin

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"math"
	"os"
	"reflect"
	"sort"
	"strconv"
	"strings"
	"time"
)

const (
	defaultListLimit = 200
	defaultTailLines = 100
	tailWindow       = 4 * 1024 * 1024
	searchFileMax    = 32 * 1024 * 1024
	searchChunk      = 1024 * 1024
	searchHitsShown  = 50
	searchDefaultS   = 100
)

func mtimeMs(info fs.FileInfo) any {
	ms := info.ModTime().UnixMilli()
	if ms < 0 {
		return nil
	}
	return uint64(ms)
}

func pathExpand(product *Product, p Params) (any, error) {
	path, err := product.Resolve(p)
	if err != nil {
		return nil, err
	}
	return map[string]any{"path": path, "exists": exists(path)}, nil
}

func fileStat(product *Product, p Params) (any, error) {
	path, err := product.Resolve(p)
	if err != nil {
		return nil, err
	}
	info, err := os.Stat(path)
	if errors.Is(err, fs.ErrNotExist) {
		return map[string]any{"path": path, "exists": false}, nil
	}
	if err != nil {
		return nil, fmt.Errorf("stat %s: %v", path, err)
	}
	return map[string]any{
		"path":     path,
		"exists":   true,
		"is_dir":   info.IsDir(),
		"size":     uint64(info.Size()),
		"mtime_ms": mtimeMs(info),
	}, nil
}

type listed struct {
	name string
	path string
	info fs.FileInfo
}

func dirList(product *Product, p Params) (any, error) {
	dir, err := product.Resolve(p)
	if err != nil {
		return nil, err
	}
	filesOnly := BoolOf(p, "files_only")
	limit := uint64(defaultListLimit)
	if n, err := U64Of(p, "limit"); err != nil {
		return nil, err
	} else if n != nil {
		limit = *n
	}
	// Entries read before a failure still count.
	listing, err := os.ReadDir(dir)
	if err != nil && len(listing) == 0 {
		return nil, fmt.Errorf("list %s: %v", dir, err)
	}
	found := []listed{}
	for _, entry := range listing {
		name := entry.Name()
		path := join(dir, name)
		info, err := os.Stat(path)
		if err != nil {
			continue
		}
		if filesOnly && (!info.Mode().IsRegular() || info.Size() == 0 ||
			strings.HasPrefix(name, ".") || strings.EqualFold(name, "desktop.ini")) {
			continue
		}
		found = append(found, listed{name, path, info})
	}
	sort.Slice(found, func(i, j int) bool { return found[i].name < found[j].name })
	entries := []any{}
	for i, f := range found {
		if uint64(i) >= limit {
			break
		}
		entries = append(entries, map[string]any{
			"name":     f.name,
			"path":     f.path,
			"size":     uint64(f.info.Size()),
			"is_dir":   f.info.IsDir(),
			"mtime_ms": mtimeMs(f.info),
		})
	}
	return map[string]any{"path": dir, "count": len(entries), "entries": entries}, nil
}

func fileHead(product *Product, p Params) (any, error) {
	path, err := product.Resolve(p)
	if err != nil {
		return nil, err
	}
	wanted := uint64(200)
	if n, err := U64Of(p, "bytes"); err != nil {
		return nil, err
	} else if n != nil {
		wanted = *n
	}
	file, err := os.Open(path)
	if err != nil {
		return nil, fmt.Errorf("open %s: %v", path, err)
	}
	defer file.Close()
	buf, err := io.ReadAll(io.LimitReader(file, int64(min(wanted, uint64(math.MaxInt64)))))
	if err != nil {
		return nil, fmt.Errorf("read %s: %v", path, err)
	}
	return map[string]any{"path": path, "bytes": len(buf), "text": lossy(buf)}, nil
}

// textLines splits at `\n` or `\r\n`; a final newline ends the last line and starts none.
func textLines(text string) []string {
	out := []string{}
	for text != "" {
		line, rest, ended := strings.Cut(text, "\n")
		if ended {
			line = strings.TrimSuffix(line, "\r")
		}
		out = append(out, line)
		text = rest
	}
	return out
}

// TailLines are the lines that are not blank in the last 4 MiB of a file; a first line cut by that window is dropped.
func TailLines(path string) ([]string, error) {
	file, err := os.Open(path)
	if err != nil {
		return nil, fmt.Errorf("open %s: %v", path, err)
	}
	defer file.Close()
	info, err := file.Stat()
	if err != nil {
		return nil, fmt.Errorf("stat %s: %v", path, err)
	}
	start := max(info.Size()-tailWindow, 0)
	if _, err := file.Seek(start, io.SeekStart); err != nil {
		return nil, fmt.Errorf("seek %s: %v", path, err)
	}
	raw, err := io.ReadAll(file)
	if err != nil {
		return nil, fmt.Errorf("read %s: %v", path, err)
	}
	all := textLines(lossy(raw))
	if start > 0 && len(all) > 0 {
		all = all[1:]
	}
	kept := []string{}
	for _, line := range all {
		if strings.TrimSpace(line) != "" {
			kept = append(kept, line)
		}
	}
	return kept, nil
}

func fileTail(product *Product, p Params) (any, error) {
	path, err := product.Resolve(p)
	if err != nil {
		return nil, err
	}
	wanted := uint64(defaultTailLines)
	if n, err := U64Of(p, "lines"); err != nil {
		return nil, err
	} else if n != nil {
		wanted = *n
	}
	fields, err := StrList(p, "fields")
	if err != nil {
		return nil, err
	}
	kept, err := TailLines(path)
	if err != nil {
		return nil, err
	}
	if marker, ok := StrOf(p, "after"); ok {
		for at := len(kept) - 1; at >= 0; at-- {
			if kept[at] == marker {
				kept = kept[at+1:]
				break
			}
		}
	}
	last := kept
	if uint64(len(kept)) > wanted {
		last = kept[len(kept)-int(wanted):]
	}
	bad := 0
	for _, line := range last {
		value, err := ParseJSON(line)
		object, ok := value.(map[string]any)
		if err != nil || !ok {
			bad++
			continue
		}
		for _, f := range fields {
			if _, has := object[f]; !has {
				bad++
				break
			}
		}
	}
	lastLine := ""
	if len(last) > 0 {
		lastLine = last[len(last)-1]
	}
	return map[string]any{
		"path":      path,
		"count":     len(last),
		"bad":       bad,
		"parsed_ok": len(last) > 0 && bad == 0,
		"last_line": lastLine,
		"text":      strings.Join(last, "\n"),
	}, nil
}

// LogFields are one event log line's fields: `key=value` words on Windows, the first of a key winning, and a JSON
// object elsewhere. A line that is neither has none.
func LogFields(line string) map[string]any {
	if !onWindows {
		value, _ := ParseJSON(line)
		if object, ok := value.(map[string]any); ok {
			return object
		}
		return map[string]any{}
	}
	out := map[string]any{}
	for _, word := range strings.Fields(line) {
		if key, value, ok := strings.Cut(word, "="); ok {
			if _, seen := out[key]; !seen {
				out[key] = value
			}
		}
	}
	return out
}

func logEvents(product *Product, p Params) (any, error) {
	events, err := StrList(p, "events")
	if err != nil {
		return nil, err
	}
	if len(events) == 0 {
		return nil, errors.New("the step needs a non-empty `events` array")
	}
	since, _ := StrOf(p, "since")
	home, err := product.DataHome()
	if err != nil {
		return nil, err
	}
	path := join(home, product.EventLog)
	lines, err := TailLines(path)
	if err != nil {
		return nil, err
	}
	lastAt := ""
	count := 0
	for _, line := range lines {
		fields := LogFields(line)
		at, ok := fields["ts"].(string)
		if !ok {
			continue
		}
		if event, ok := fields["event"].(string); ok && at > since {
			for _, wanted := range events {
				if wanted == event {
					count++
					break
				}
			}
		}
		if at > lastAt {
			lastAt = at
		}
	}
	return map[string]any{"path": path, "last_at": lastAt, "count": count}, nil
}

func asciiLower(b []byte) {
	for i, c := range b {
		if 'A' <= c && c <= 'Z' {
			b[i] = c + ('a' - 'A')
		}
	}
}

// fileHas reads in chunks, keeping enough of each to find a needle that crosses two.
func fileHas(path string, needle []byte, fold bool) (bool, error) {
	file, err := os.Open(path)
	if err != nil {
		return false, err
	}
	defer file.Close()
	keep := max(len(needle)-1, 0)
	carry := []byte{}
	chunk := make([]byte, searchChunk)
	for {
		read, err := file.Read(chunk)
		if read > 0 {
			window := append(carry, chunk[:read]...)
			if fold {
				asciiLower(window)
			}
			if bytes.Contains(window, needle) {
				return true, nil
			}
			carry = append([]byte{}, window[max(len(window)-keep, 0):]...)
		}
		if errors.Is(err, io.EOF) {
			return false, nil
		}
		if err != nil {
			return false, err
		}
	}
}

func textSearch(product *Product, p Params) (any, error) {
	term, err := ReqStr(p, "term")
	if err != nil {
		return nil, err
	}
	fold := BoolOf(p, "ignore_case")
	needle := []byte(term)
	nameTerm := term
	if fold {
		asciiLower(needle)
		nameTerm = strings.ToLower(term)
	}
	roots, err := StrList(p, "roots")
	if err != nil {
		return nil, err
	}
	if len(roots) == 0 {
		return nil, errors.New("the step needs a non-empty `roots` array")
	}
	deadline := time.Now().Add(Budget(p, searchDefaultS))
	stack := []string{}
	for _, r := range roots {
		dir, err := product.RootDir(r)
		if err != nil {
			return nil, err
		}
		stack = append(stack, dir)
	}
	var scanned, skippedLarge, unreadable uint64
	hits := []string{}
	for len(stack) > 0 {
		dir := stack[len(stack)-1]
		stack = stack[:len(stack)-1]
		if time.Now().After(deadline) {
			return nil, fmt.Errorf("the search was not finished in time at %s", dir)
		}
		listing, err := os.ReadDir(dir)
		if err != nil && len(listing) == 0 {
			unreadable++
			continue
		}
		for _, entry := range listing {
			name := entry.Name()
			path := join(dir, name)
			info, err := os.Lstat(path)
			if err != nil {
				unreadable++
				continue
			}
			compared := name
			if fold {
				compared = strings.ToLower(name)
			}
			named := strings.Contains(compared, nameTerm)
			if named {
				hits = append(hits, path)
			}
			switch {
			case info.IsDir():
				stack = append(stack, path)
			case info.Mode().IsRegular():
				if info.Size() > searchFileMax {
					skippedLarge++
					continue
				}
				scanned++
				has, err := fileHas(path, needle, fold)
				if err != nil {
					unreadable++
				} else if has && !named {
					hits = append(hits, path)
				}
			}
		}
	}
	return map[string]any{
		"count":         len(hits),
		"hits":          hits[:min(len(hits), searchHitsShown)],
		"files_scanned": scanned,
		"skipped_large": skippedLarge,
		"unreadable":    unreadable,
	}, nil
}

func appExists(product *Product, p Params) (any, error) {
	name, err := ReqStr(p, "path")
	if err != nil {
		return nil, err
	}
	places := []string{"/Applications"}
	if onWindows {
		install, err := product.InstallDir()
		if err != nil {
			return nil, err
		}
		// The folder that holds the install folder.
		places = []string{strings.TrimSuffix(install, `\`+product.Name)}
	} else {
		home, err := UserHome()
		if err != nil {
			return nil, err
		}
		places = append(places, join(home, "Applications"))
	}
	for _, dir := range places {
		if candidate := join(dir, name); exists(candidate) {
			return map[string]any{"exists": true, "path": candidate}, nil
		}
	}
	return map[string]any{"exists": false, "path": nil}, nil
}

// parseF64 takes decimal numbers, `inf` and `nan`; no hex and no digit separators.
func parseF64(text string) (float64, bool) {
	if strings.ContainsAny(text, "xX_") {
		return 0, false
	}
	n, err := strconv.ParseFloat(text, 64)
	return n, err == nil
}

func numberOf(p Params, key string) (*float64, error) {
	switch x := p[key].(type) {
	case nil:
		return nil, nil
	case json.Number, Float:
		n, ok := asFloat(x)
		if !ok {
			return nil, fmt.Errorf("`%s` is not a finite number", key)
		}
		return &n, nil
	case string:
		n, ok := parseF64(strings.TrimRight(strings.TrimSpace(x), "%"))
		if !ok || math.IsNaN(n) || math.IsInf(n, 0) {
			return nil, fmt.Errorf("`%s` must be a number, got `%s`", key, x)
		}
		return &n, nil
	}
	return nil, fmt.Errorf("`%s` must be a number", key)
}

func firstNumber(text string) (float64, bool) {
	digit := func(r rune) bool { return '0' <= r && r <= '9' }
	start := strings.IndexFunc(text, digit)
	if start < 0 {
		return 0, false
	}
	rest := text[start:]
	if end := strings.IndexFunc(rest, func(r rune) bool { return !digit(r) && r != '.' }); end >= 0 {
		rest = rest[:end]
	}
	return parseF64(strings.TrimRight(rest, "."))
}

func bandOf(value, watch, critical float64) string {
	switch {
	case value >= critical:
		return "red"
	case value >= watch:
		return "orange"
	}
	return "green"
}

// fieldMatches: equal values of the same JSON type, or a string that is the field written out.
func fieldMatches(row any, name string, equals any) bool {
	object, ok := row.(map[string]any)
	if !ok {
		return false
	}
	found, ok := object[name]
	if !ok {
		return false
	}
	if reflect.DeepEqual(found, equals) {
		return true
	}
	text, isText := equals.(string)
	if !isText {
		return false
	}
	if s, ok := found.(string); ok {
		return s == text
	}
	shown, err := marshal(found)
	return err == nil && string(shown) == text
}

func counted(rows []any, p Params) int {
	name, hasName := StrOf(p, "field")
	equals, hasEquals := p["equals"]
	if !hasName || !hasEquals {
		return len(rows)
	}
	n := 0
	for _, row := range rows {
		if fieldMatches(row, name, equals) {
			n++
		}
	}
	return n
}

func saturatingInt(x float64) int64 {
	switch {
	case math.IsNaN(x):
		return 0
	case x >= math.MaxInt64:
		return math.MaxInt64
	case x <= math.MinInt64:
		return math.MinInt64
	}
	return int64(x)
}

// calcValue answers `value` with its tolerance and band.
func calcValue(p Params, v float64, out map[string]any) error {
	var failed error
	// read is the number at key, or fallback; the first refusal is kept in failed.
	read := func(key string, fallback float64) float64 {
		if failed != nil {
			return fallback
		}
		n, err := numberOf(p, key)
		if err != nil {
			failed = err
		}
		if n == nil {
			return fallback
		}
		return *n
	}
	minus := math.Abs(read("minus", 0))
	plus := math.Abs(read("plus", 0))
	slack := math.Abs(v) * math.Abs(read("percent", 0)) / 100
	if p["percent"] == nil {
		slack = 0
	}
	watch := read("watch", 0)
	critical := read("critical", 0)
	scale := read("scale", 1)
	if failed != nil {
		return failed
	}
	out["value"] = Float(v)
	out["rounded"] = saturatingInt(math.Round(v))
	out["low"] = Float(v - minus - slack)
	out["high"] = Float(v + plus + slack)
	if p["watch"] != nil && p["critical"] != nil {
		out["band"] = bandOf(v, watch*scale, critical*scale)
	}
	return nil
}

func calc(p Params) (any, error) {
	out := map[string]any{}
	value, err := numberOf(p, "value")
	if err != nil {
		return nil, err
	}
	if value != nil {
		if err := calcValue(p, *value, out); err != nil {
			return nil, err
		}
	}
	free, err := numberOf(p, "free")
	if err != nil {
		return nil, err
	}
	total, err := numberOf(p, "total")
	if err != nil {
		return nil, err
	}
	if free != nil && total != nil {
		if *total <= 0 {
			return nil, errors.New("`total` must be above zero")
		}
		used := (*total - *free) / *total * 100
		level, alerts := "none", 0
		if used >= 90 {
			level, alerts = "90", 1
		} else if used >= 70 {
			level, alerts = "70", 1
		}
		out["used_percent"] = Float(used)
		out["drive_level"] = level
		out["drive_alerts"] = alerts
	}
	switch items := p["items"].(type) {
	case nil:
	case []any:
		out["count"] = counted(items, p)
	case map[string]any:
		out["count"] = len(items)
	case string:
		parsed, err := ParseJSON(items)
		if err != nil {
			return nil, fmt.Errorf("`items` is not JSON: %v", err)
		}
		switch rows := parsed.(type) {
		case []any:
			out["count"] = counted(rows, p)
		case map[string]any:
			out["count"] = len(rows)
		default:
			return nil, errors.New("`items` must hold an array or an object")
		}
	default:
		return nil, errors.New("`items` must be an array, an object or JSON text")
	}
	if text, ok := StrOf(p, "text"); ok {
		n, ok := firstNumber(text)
		if !ok {
			return nil, fmt.Errorf("no number in `%s`", text)
		}
		out["number"] = Float(n)
	}
	if text, ok := StrOf(p, "json"); ok && strings.TrimSpace(text) != "" {
		parsed, err := ParseJSON(text)
		if err != nil {
			return nil, fmt.Errorf("`json` is not JSON: %v", err)
		}
		out["parsed"] = parsed
	}
	if len(out) == 0 {
		return nil, errors.New("calc needs `value`, `free` and `total`, `items`, `text` or `json`")
	}
	return out, nil
}

// OSRead is the `os_read` kind; an app answers its own `what` values first.
func OSRead(product *Product, link *Link, p Params) (any, error) {
	what, err := ReqStr(p, "what")
	if err != nil {
		return nil, err
	}
	switch what {
	case "path_expand":
		return pathExpand(product, p)
	case "calc":
		return calc(p)
	case "work_area":
		return workArea(link, p)
	case "file_stat":
		return fileStat(product, p)
	case "dir_list":
		return dirList(product, p)
	case "file_head":
		return fileHead(product, p)
	case "file_tail":
		return fileTail(product, p)
	case "log_events":
		return logEvents(product, p)
	case "text_search":
		return textSearch(product, p)
	case "app_exists":
		return appExists(product, p)
	case "signature":
		return signature(product, link, p)
	case "nvidia_smi":
		return nvidiaSMI(link, p)
	case "token_elevated":
		return tokenElevated(link, p)
	case "startup_entry":
		return startupEntry(product, link, p)
	case "clipboard_read":
		return clipboardRead(link, p)
	case "github_latest_release":
		return githubLatestRelease(product, link, p)
	case "macos_shortcuts_list":
		return macosShortcutsList(link, p)
	case "dictionary_lookup":
		return dictionaryLookup(link, p)
	case "tcc_state":
		return tccState(product, link, p)
	case "tcc_entries_for_removed_apps":
		return tccEntriesForRemovedApps(link, p)
	case "helper_registration":
		return helperRegistration(product, link, p)
	}
	return nil, fmt.Errorf("os_read does not know `what = \"%s\"`", what)
}
