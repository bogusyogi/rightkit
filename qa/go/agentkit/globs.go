package agentkit

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"path"
	"path/filepath"
	"sort"
	"strings"
)

type trieNode struct {
	children map[rune]*trieNode
	end      bool
}

func newTrieNode() *trieNode {
	return &trieNode{children: map[rune]*trieNode{}}
}

func classOf(chars []rune) string {
	set := map[rune]bool{'/': true}
	for _, char := range chars {
		set[char] = true
	}
	var body []rune
	for char := range set {
		if char != '-' {
			body = append(body, char)
		}
	}
	sort.Slice(body, func(i, j int) bool { return body[i] < body[j] })
	text := string(body)
	if set['-'] {
		text += "-"
	}
	return "[!" + text + "]"
}

func escapeGlob(text string) string {
	var out strings.Builder
	for _, char := range text {
		if strings.ContainsRune("*?[]{}!", char) {
			out.WriteString("[" + string(char) + "]")
		} else {
			out.WriteRune(char)
		}
	}
	return out.String()
}

func ComplementGlobs(names []string) []string {
	root := newTrieNode()
	for _, name := range names {
		node := root
		for _, char := range name {
			next, ok := node.children[char]
			if !ok {
				next = newTrieNode()
				node.children[char] = next
			}
			node = next
		}
		node.end = true
	}
	var out []string
	var walk func(node *trieNode, prefix string)
	walk = func(node *trieNode, prefix string) {
		var chars []rune
		for char := range node.children {
			chars = append(chars, char)
		}
		sort.Slice(chars, func(i, j int) bool { return chars[i] < chars[j] })
		if prefix != "" && !node.end {
			out = append(out, escapeGlob(prefix))
		}
		if len(chars) > 0 {
			out = append(out, escapeGlob(prefix)+classOf(chars)+"*")
		} else if node.end {
			out = append(out, escapeGlob(prefix)+"[!/]*")
		}
		for _, char := range chars {
			walk(node.children[char], prefix+string(char))
		}
	}
	walk(root, "")
	return out
}

func pathParts(root string) []string {
	cleaned := path.Clean(strings.TrimRight(root, "/"))
	if cleaned == "." || cleaned == "" {
		return nil
	}
	return strings.Split(strings.TrimPrefix(cleaned, "/"), "/")
}

func marshalString(text string) string {
	var buffer bytes.Buffer
	encoder := json.NewEncoder(&buffer)
	encoder.SetEscapeHTML(false)
	encoder.Encode(text)
	return strings.TrimRight(buffer.String(), "\n")
}

func WriteFence(prompt, data string) (int, error) {
	rootsFile := strings.TrimSuffix(prompt, filepath.Ext(prompt)) + ".roots"
	content, err := os.ReadFile(rootsFile)
	if err != nil {
		return 0, nil
	}
	var roots []string
	for _, line := range strings.Split(string(content), "\n") {
		if line = strings.TrimSpace(line); line != "" {
			roots = append(roots, line)
		}
	}
	keep := map[string]map[string]bool{}
	full := map[string]bool{}
	for _, root := range roots {
		parts := pathParts(root)
		full[strings.Join(parts, "\x00")] = true
		for i := range parts {
			key := strings.Join(parts[:i], "\x00")
			if keep[key] == nil {
				keep[key] = map[string]bool{}
			}
			keep[key][parts[i]] = true
		}
	}
	var parents []string
	for key := range keep {
		parents = append(parents, key)
	}
	sort.Strings(parents)
	var globs []string
	for _, parent := range parents {
		if full[parent] {
			continue
		}
		prefix := ""
		if parent != "" {
			prefix = strings.ReplaceAll(parent, "\x00", "/") + "/"
		}
		var children []string
		for child := range keep[parent] {
			children = append(children, child)
		}
		sort.Strings(children)
		for _, pattern := range ComplementGlobs(children) {
			globs = append(globs, prefix+pattern, prefix+pattern+"/**")
		}
	}
	state := filepath.Join(data, filepath.FromSlash(product.ConfigDir))
	if err := os.MkdirAll(state, 0o755); err != nil {
		return 0, err
	}
	body := product.FenceHeader + "[permissions]\n"
	body += "deny-write-globs = [\n"
	for _, glob := range globs {
		body += fmt.Sprintf("  %s,\n", marshalString(glob))
	}
	body += "]\n"
	return len(globs), os.WriteFile(filepath.Join(state, "config.toml"), []byte(body), 0o644)
}
