package dogfood

import (
	"encoding/json"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"time"
)

var safeHTTPMethods = SetOf("GET", "HEAD", "OPTIONS")

var mutatingCLIVerbs = SetOf(
	"stop", "run", "exec", "send", "delete", "remove", "rm", "approve", "deny",
	"kill", "set", "add", "create", "apply", "install", "uninstall", "login",
	"logout", "reset", "init", "restore", "import",
)

var sensitiveFlagWords = []string{"key", "token", "secret", "password", "auth"}

const Redacted = "[REDACTED]"

func sensitiveFlag(arg string) bool {
	name := strings.ToLower(strings.TrimLeft(arg, "-"))
	for _, word := range sensitiveFlagWords {
		if strings.Contains(name, word) {
			return true
		}
	}
	return false
}

func RedactArgv(argv []string) []string {
	out := make([]string, 0, len(argv))
	hideNext := false
	for _, arg := range argv {
		switch {
		case hideNext:
			out = append(out, Redacted)
			hideNext = false
		case strings.HasPrefix(arg, "-") && strings.Contains(arg, "="):
			flag, _, _ := strings.Cut(arg, "=")
			if sensitiveFlag(flag) {
				out = append(out, flag+"="+Redacted)
			} else {
				out = append(out, arg)
			}
		case strings.HasPrefix(arg, "-") && sensitiveFlag(arg):
			out = append(out, arg)
			hideNext = true
		default:
			out = append(out, arg)
		}
	}
	return out
}

func IsMutatingHTTP(method string) bool {
	return !safeHTTPMethods[strings.ToUpper(method)]
}

func IsMutatingCLI(argv []string) bool {
	var words []string
	for _, arg := range argv {
		if !strings.HasPrefix(arg, "-") {
			words = append(words, arg)
		}
	}
	for i, word := range words {
		if i < 2 && mutatingCLIVerbs[word] {
			return true
		}
	}
	return false
}

type MutationJournal struct {
	Path string
	mu   sync.Mutex
}

func NewMutationJournal(path string) (*MutationJournal, error) {
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return nil, err
	}
	return &MutationJournal{Path: path}, nil
}

func (j *MutationJournal) Record(surface string, methodOrArgv any, route string, status any, journey string) error {
	entry := map[string]any{
		"at":      time.Now().UTC().Format("2006-01-02T15:04:05Z"),
		"surface": surface,
		"method":  methodOrArgv,
		"route":   route,
		"status":  status,
		"journey": journey,
	}
	encoded, err := MarshalSorted(entry)
	if err != nil {
		return err
	}
	line := Redact(encoded)
	j.mu.Lock()
	defer j.mu.Unlock()
	file, err := os.OpenFile(j.Path, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o644)
	if err != nil {
		return err
	}
	defer file.Close()
	_, err = file.WriteString(line + "\n")
	return err
}

func MarshalSorted(entry map[string]any) (string, error) {
	keys := make([]string, 0, len(entry))
	for key := range entry {
		keys = append(keys, key)
	}
	sort.Strings(keys)
	var builder strings.Builder
	builder.WriteString("{")
	for i, key := range keys {
		if i > 0 {
			builder.WriteString(", ")
		}
		name, _ := json.Marshal(key)
		value, err := json.Marshal(entry[key])
		if err != nil {
			return "", err
		}
		builder.Write(name)
		builder.WriteString(": ")
		builder.Write(value)
	}
	builder.WriteString("}")
	return builder.String(), nil
}

func (j *MutationJournal) Entries() ([]map[string]any, error) {
	data, err := os.ReadFile(j.Path)
	if os.IsNotExist(err) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	var entries []map[string]any
	for _, line := range strings.Split(string(data), "\n") {
		if strings.TrimSpace(line) == "" {
			continue
		}
		var entry map[string]any
		if err := json.Unmarshal([]byte(line), &entry); err != nil {
			return nil, err
		}
		entries = append(entries, entry)
	}
	return entries, nil
}
