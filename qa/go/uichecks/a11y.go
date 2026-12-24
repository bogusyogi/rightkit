package uichecks

import (
	"errors"
	"fmt"
	"path"
	"path/filepath"
	"regexp"
	"strings"
)

var (
	nameable         = regexp.MustCompile(`aria-label|aria-labelledby|title=|\{\.\.\.`)
	buttonOpen       = regexp.MustCompile(`<button\b`)
	buttonClose      = regexp.MustCompile(`</button>`)
	markupTag        = regexp.MustCompile(`<[^>]*>`)
	expression       = regexp.MustCompile(`(?s)\{.*?\}`)
	wordText         = regexp.MustCompile(`[A-Za-z]{2,}`)
	iconElement      = regexp.MustCompile(`<(Icon|svg)\b`)
	positiveTabIndex = regexp.MustCompile(`tabIndex=\{?["']?[1-9]`)
	staticTag        = regexp.MustCompile(`<(div|span|li)\b`)
	listboxOption    = regexp.MustCompile(`\{\.\.\.` + jsS + `*\w+\.getOptionProps\(`)
	clickHandler     = regexp.MustCompile(`onClick=`)
	roleAttribute    = regexp.MustCompile(`role=`)
	keyHandler       = regexp.MustCompile(`onKeyDown|onKeyUp|onKeyPress`)
	fieldTag         = regexp.MustCompile(`<(input|textarea)\b`)
	textareaTag      = regexp.MustCompile(`<textarea\b`)
	nonTextType      = regexp.MustCompile(`type=\{?["']?(checkbox|radio|hidden|submit|button|file|range)`)
	fieldName        = regexp.MustCompile(`aria-label|aria-labelledby|\{\.\.\.`)
	outlineRemoved   = regexp.MustCompile(`outline:` + jsS + `*(none|0)`)
	focusVisibleWord = regexp.MustCompile(`focus-visible`)
	assertiveRegion  = regexp.MustCompile(`aria-live=["{]?["']?assertive`)
	alertDialog      = regexp.MustCompile(`role="alertdialog"`)
	politeRegion     = regexp.MustCompile(`aria-live="polite"`)
	focusVisibleRule = regexp.MustCompile(`:focus-visible`)
	extension        = regexp.MustCompile(`\.[^.]+$`)
)

func stripOpeningTag(element string) string {
	depth := 0
	quote := byte(0)
	for i := 0; i < len(element); i++ {
		c := element[i]
		if quote != 0 {
			if c == quote && (i == 0 || element[i-1] != '\\') {
				quote = 0
			}
			continue
		}
		switch {
		case c == '"' || c == '\'' || c == '`':
			quote = c
		case c == '{':
			depth++
		case c == '}':
			depth--
		case c == '>' && depth == 0:
			return element[i+1:]
		}
	}
	return ""
}

// A11yContract checks accessible names, keyboard reach and focus styling of the sources, the live
// regions of the blocking prompts and of the announcer, and the stylesheet's focus-visible rule.
// A named file that is missing is a finding; a source pattern that matches nothing is an error.
func A11yContract(o A11yOptions) ([]Violation, error) {
	if o.AppRoot == "" || (o.Announcer == "" && !o.SourcesOnly) {
		return nil, errors.New("uichecks: A11yContract needs AppRoot and Announcer")
	}
	stylesheet := orDefault(o.Stylesheet, defaultStylesheet)
	files, err := sourceFiles(o.AppRoot, orDefault(o.Sources, defaultSources))
	if err != nil {
		return nil, err
	}
	found := &collector{root: o.AppRoot}
	for _, file := range files {
		src, err := readText(file)
		if err != nil {
			return nil, err
		}
		a11yLines(found, file, strings.Split(src, "\n"))
	}
	if o.SourcesOnly {
		return found.violations, nil
	}

	for _, rel := range o.BlockingPrompts {
		prompt := under(o.AppRoot, rel)
		present, err := exists(prompt)
		if err != nil {
			return nil, err
		}
		if !present {
			found.add(prompt, 0, "missing-file", fmt.Sprintf("expected file %s not found", rel))
			continue
		}
		source, err := readText(prompt)
		if err != nil {
			return nil, err
		}
		if !assertiveRegion.MatchString(source) {
			found.add(prompt, 0, "blocking-prompt-silent", "run-blocking prompt has no assertive live region")
		}
		if !alertDialog.MatchString(source) {
			found.add(prompt, 0, "blocking-prompt-role", `run-blocking prompt should use role="alertdialog"`)
		}
	}

	announcer := under(o.AppRoot, o.Announcer)
	name := extension.ReplaceAllString(path.Base(filepath.ToSlash(o.Announcer)), "")
	present, err := exists(announcer)
	if err != nil {
		return nil, err
	}
	if !present {
		found.add(announcer, 0, "missing-run-announcer", fmt.Sprintf("no %s — replies are never announced", name))
	} else {
		source, err := readText(announcer)
		if err != nil {
			return nil, err
		}
		if !politeRegion.MatchString(source) {
			found.add(announcer, 0, "announcer-not-polite", name+" must use a polite live region")
		}
	}

	cssPath := under(o.AppRoot, stylesheet)
	css, err := readText(cssPath)
	if err != nil {
		return nil, err
	}
	if !focusVisibleRule.MatchString(css) {
		found.add(cssPath, 0, "missing-focus-visible", "no :focus-visible styling in "+path.Base(filepath.ToSlash(stylesheet)))
	}
	return found.violations, nil
}

func a11yLines(found *collector, file string, lines []string) {
	for i, line := range lines {
		n := i + 1

		if buttonOpen.MatchString(line) {
			end := i + 30
			for j := i; j < len(lines); j++ {
				if buttonClose.MatchString(lines[j]) {
					end = j + 1
					break
				}
			}
			element := strings.Join(window(lines, i, end), "\n")
			if !nameable.MatchString(element) {
				children := markupTag.ReplaceAllString(stripOpeningTag(element), " ")
				hasExpression := expression.MatchString(children)
				hasText := wordText.MatchString(expression.ReplaceAllString(children, " "))
				if iconElement.MatchString(element) && !hasText && !hasExpression {
					found.add(file, n, "icon-button-unnamed", "icon-only <button> without aria-label/title")
				}
			}
		}

		if positiveTabIndex.MatchString(line) {
			found.add(file, n, "positive-tabindex", "tabIndex > 0 disrupts natural tab order")
		}

		tag := ""
		if m := staticTag.FindStringIndex(line); m != nil {
			tag = openingTagAt(lines, i, m[0])
		}
		if clickHandler.MatchString(tag) && !listboxOption.MatchString(tag) {
			if !roleAttribute.MatchString(tag) || !keyHandler.MatchString(tag) {
				found.add(file, n, "click-without-keyboard", "onClick on non-interactive element without role + key handler")
			}
		}

		if m := fieldTag.FindStringIndex(line); m != nil {
			field := openingTagAt(lines, i, m[0])
			textEntry := textareaTag.MatchString(field) || !nonTextType.MatchString(field)
			back := strings.Join(window(lines, i-8, i), "\n")
			wrapped := strings.LastIndex(back, "<label") > strings.LastIndex(back, "</label>")
			if textEntry && !fieldName.MatchString(field) && !wrapped {
				found.add(file, n, "input-without-label", "text input has no accessible name (placeholder is not a label)")
			}
		}

		if outlineRemoved.MatchString(line) && !focusVisibleWord.MatchString(strings.Join(window(lines, i-3, i+3), " ")) {
			found.add(file, n, "focus-outline-suppressed", "outline removed with no focus-visible alternative nearby")
		}
	}
}
