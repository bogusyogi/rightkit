package registry

import (
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
)

var (
	swiftComment     = regexp.MustCompile(`(?m)(^|\s)//.*$`)
	swiftSpace       = regexp.MustCompile(`\s+`)
	swiftDeclaration = regexp.MustCompile(`\.(library|executable|target|testTarget|executableTarget)\(name:"([^"]+)"`)
	swiftPath        = regexp.MustCompile(`,path:"([^"]*)"`)
	swiftResource    = regexp.MustCompile(`\.(?:process|copy|embedInCode)\("([^"]+)"`)
)

// swiftManifests holds the Package.swift that apps resolve to the one in swift/RightKitSwift that is built and tested: the same text
// in any order of its products and targets, but for the path of each target, which must be that target's own folder.
func (p *Publisher) swiftManifests() error {
	root, err := swiftManifest(filepath.Join(p.Repo, "Package.swift"))
	if err != nil {
		return err
	}
	nested, err := swiftManifest(filepath.Join(p.Repo, filepath.FromSlash(swiftFolder), "Package.swift"))
	if err != nil {
		return err
	}
	targets := 0
	for i, declared := range root {
		found := swiftDeclaration.FindStringSubmatch(declared)
		if found == nil || strings.HasPrefix(declared, ".library") || strings.HasPrefix(declared, ".executable(") {
			continue
		}
		targets++
		folder := swiftFolder + "/Sources/" + found[2]
		if found[1] == "testTarget" {
			folder = swiftFolder + "/Tests/" + found[2]
		}
		paths := swiftPath.FindAllStringSubmatch(declared, -1)
		if len(paths) != 1 || paths[0][1] != folder {
			return fmt.Errorf("Package.swift: target %s must have the path %s", found[2], folder)
		}
		root[i] = swiftPath.ReplaceAllString(declared, "")
		if info, err := os.Stat(filepath.Join(p.Repo, filepath.FromSlash(folder))); err != nil || !info.IsDir() {
			return fmt.Errorf("Package.swift: target %s has no folder %s", found[2], folder)
		}
		for _, resource := range swiftResource.FindAllStringSubmatch(declared, -1) {
			if _, err := os.Stat(filepath.Join(p.Repo, filepath.FromSlash(folder), filepath.FromSlash(resource[1]))); err != nil {
				return fmt.Errorf("Package.swift: target %s: %w", found[2], err)
			}
		}
	}
	if targets == 0 {
		return fmt.Errorf("Package.swift declares no target")
	}
	slices.Sort(root)
	slices.Sort(nested)
	if slices.Equal(root, nested) {
		return nil
	}
	for _, text := range root {
		if !slices.Contains(nested, text) {
			return fmt.Errorf("Package.swift has drifted: %s/Package.swift has no %.200s", swiftFolder, text)
		}
	}
	for _, text := range nested {
		if !slices.Contains(root, text) {
			return fmt.Errorf("Package.swift has drifted: it has no %.200s", text)
		}
	}
	return fmt.Errorf("Package.swift has drifted from %s/Package.swift: one of them declares something twice", swiftFolder)
}

// swiftManifest returns each product and target without spaces or comments, the tools version, and all that is left between them.
func swiftManifest(file string) ([]string, error) {
	raw, err := os.ReadFile(file)
	if err != nil {
		return nil, err
	}
	tools, _, _ := strings.Cut(string(raw), "\n")
	if !strings.HasPrefix(tools, "// swift-tools-version:") {
		return nil, fmt.Errorf("%s does not start with its swift-tools-version", file)
	}
	text := swiftSpace.ReplaceAllString(swiftComment.ReplaceAllString(string(raw), ""), "")
	parts, rest := []string{strings.TrimSpace(tools)}, ""
	for {
		at := swiftDeclaration.FindStringIndex(text)
		if at == nil {
			return append(parts, rest+text), nil
		}
		end := closing(text, at[0]+strings.Index(text[at[0]:], "("))
		if end < 0 {
			return nil, fmt.Errorf("%s: a bracket is never closed", file)
		}
		parts, rest = append(parts, text[at[0]:end]), rest+text[:at[0]]
		text = strings.TrimPrefix(text[end:], ",")
	}
}

// closing is where the bracket that opens at start has closed. A bracket in a string does not count.
func closing(text string, start int) int {
	depth, quoted := 0, false
	for i := start; i < len(text); i++ {
		switch c := text[i]; {
		case quoted && c == '\\':
			i++
		case c == '"':
			quoted = !quoted
		case !quoted && c == '(':
			depth++
		case !quoted && c == ')':
			if depth--; depth == 0 {
				return i + 1
			}
		}
	}
	return -1
}
