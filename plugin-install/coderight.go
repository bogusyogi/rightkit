package plugininstall

import (
	"bytes"
	"encoding/json"
	"fmt"
	"path"
	"path/filepath"
	"reflect"
	"runtime"
	"slices"
	"strings"

	"github.com/pelletier/go-toml/v2"
)

// CodeRight hands a hook the tool's arguments in one environment variable and
// refuses the call when they do not fit (32 KiB on Windows, 120 KiB elsewhere), so
// a PreToolUse hook without a matcher for commands stops larger files from being
// written. PostToolUse brings neither the arguments nor the result.

func codeRightMarks(p Product) (begin, end string) {
	return "# >>> " + p.ID + " hooks (written by " + p.ID + " setup; do not edit) >>>", "# <<< " + p.ID + " hooks <<<"
}

// codeRightCommand is one string CodeRight gives to sh -c or cmd /C. On Windows
// that call escapes a double quote in a way cmd does not read, so the path is
// escaped with carets instead. A PreToolUse hook that cannot start refuses the
// tool, so sh first looks whether the product is still there.
func codeRightCommand(launcher, name, goos string) string {
	launcher = filepath.ToSlash(launcher)
	if goos != "windows" {
		return `[ ! -f "` + launcher + `" ] || sh "` + launcher + `" coderight ` + name
	}
	var escaped strings.Builder
	for _, r := range strings.ReplaceAll(launcher, "/", `\`) + ".cmd" {
		if strings.ContainsRune(" &()^<>|,;=", r) {
			escaped.WriteByte('^')
		}
		escaped.WriteRune(r)
	}
	return escaped.String() + " coderight " + name
}

func codeRightHooks(env HostEnv, existing []byte) ([]byte, error) {
	rest, err := codeRightWithout(env.Product, existing)
	if err != nil {
		return nil, err
	}
	var block bytes.Buffer
	begin, end := codeRightMarks(env.Product)
	block.WriteString(begin + "\n")
	for _, e := range env.Product.CodeRightHooks {
		command, err := tomlString(codeRightCommand(filepath.Join(env.pluginDir(), filepath.FromSlash(env.Product.HookLauncher)), e.Name, runtime.GOOS))
		if err != nil {
			return nil, err
		}
		fmt.Fprintf(&block, "[[hooks.%s]]\n", e.Event)
		if e.Matcher != "" {
			fmt.Fprintf(&block, "matcher = %q\n", e.Matcher)
		}
		fmt.Fprintf(&block, "command = %s\ntimeout = %d\n", command, e.Timeout)
	}
	block.WriteString(end + "\n")
	next := append([]byte{}, rest...)
	if len(next) > 0 && !bytes.HasSuffix(next, []byte("\n")) {
		next = append(next, '\n')
	}
	next = append(next, block.Bytes()...)
	var doc map[string]any
	if err := toml.Unmarshal(next, &doc); err != nil {
		return nil, fmt.Errorf("config.toml cannot take the hooks of %s and is left as it is: %w", env.Product.DisplayName, err)
	}
	return next, nil
}

// codeRightWithout returns the file without the product's hooks. CodeRight writes the
// file anew when it saves a setting, which keeps the hooks and drops comments,
// the marks of the block among them. The hooks are then found by their command,
// and the file, which has no layout of the user's left, is written anew too.
func codeRightWithout(p Product, existing []byte) ([]byte, error) {
	beginMark, endMark := codeRightMarks(p)
	launcher := "/" + p.HookLauncher
	rest := existing
	if begin := bytes.Index(rest, []byte(beginMark)); begin >= 0 {
		end := bytes.Index(rest[begin:], []byte(endMark))
		if end < 0 {
			return nil, fmt.Errorf("config.toml holds the start of the block of %s and not its end; remove the block by hand", p.DisplayName)
		}
		after := bytes.TrimPrefix(bytes.TrimPrefix(rest[begin+end+len(endMark):], []byte("\r")), []byte("\n"))
		rest = append(append([]byte{}, rest[:begin]...), after...)
	}
	if !bytes.Contains(rest, []byte(path.Base(p.HookLauncher))) {
		return rest, nil
	}
	var doc map[string]any
	if err := toml.Unmarshal(rest, &doc); err != nil {
		return nil, fmt.Errorf("config.toml is not valid TOML and is left as it is: %w", err)
	}
	hooks, _ := doc["hooks"].(map[string]any)
	found := false
	for event, value := range hooks {
		entries, ok := value.([]any)
		if !ok {
			continue
		}
		kept := slices.DeleteFunc(slices.Clone(entries), func(entry any) bool {
			table, _ := entry.(map[string]any)
			command, _ := table["command"].(string)
			return strings.Contains(strings.ReplaceAll(command, `\`, "/"), launcher) && strings.Contains(command, " coderight ")
		})
		if len(kept) == len(entries) {
			continue
		}
		found = true
		if hooks[event] = kept; len(kept) == 0 {
			delete(hooks, event)
		}
	}
	if !found {
		return rest, nil
	}
	if len(hooks) == 0 {
		delete(doc, "hooks")
	}
	return toml.Marshal(doc)
}

// codeRightSame compares what the two files say, not how they are laid out.
func codeRightSame(a, b []byte) bool {
	var left, right map[string]any
	return toml.Unmarshal(a, &left) == nil && toml.Unmarshal(b, &right) == nil && reflect.DeepEqual(left, right)
}

// tomlString writes a TOML basic string; its escapes are those of JSON.
func tomlString(text string) (string, error) {
	var out bytes.Buffer
	enc := json.NewEncoder(&out)
	enc.SetEscapeHTML(false)
	err := enc.Encode(text)
	return strings.TrimSpace(out.String()), err
}
