package uichecks

import (
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"regexp"
	"slices"
	"strings"
)

var (
	colourToken = regexp.MustCompile(`--(color-[a-z0-9-]+)` + jsS + `*:` + jsS + `*(#[0-9a-fA-F]{3,8})` + jsS + `*;`)
	themeRule   = regexp.MustCompile(`(:root\[[^{]*?\])` + jsS + `*\{([^}]*)\}`)
	themeNoise  = regexp.MustCompile(`:root|\[data-|\]|"`)
)

type theme struct {
	name   string
	tokens map[string]string
}

func tokensIn(block string) map[string]string {
	out := map[string]string{}
	for _, m := range colourToken.FindAllStringSubmatch(block, -1) {
		out[m[1]] = m[2]
	}
	return out
}

func extractThemes(css string, palettes map[string]map[string]json.RawMessage) ([]theme, error) {
	start := strings.Index(css, "@theme {")
	if start < 0 {
		return nil, errors.New("uichecks: the stylesheet has no @theme block")
	}
	block := css[start:]
	end := strings.Index(block, "\n}")
	if end < 0 {
		return nil, errors.New("uichecks: the @theme block is not closed on its own line")
	}
	base := tokensIn(block[:end])
	themes := []theme{{"dark (default)", base}}
	for _, m := range themeRule.FindAllStringSubmatch(css, -1) {
		overrides := tokensIn(m[2])
		if len(overrides) == 0 {
			continue
		}
		tokens := maps.Clone(base)
		maps.Copy(tokens, overrides)
		themes = append(themes, theme{themeNoise.ReplaceAllString(m[1], ""), tokens})
	}
	for _, id := range slices.Sorted(maps.Keys(palettes)) {
		for _, mode := range []string{"dark", "light"} {
			var record map[string]string
			if err := json.Unmarshal(palettes[id][mode], &record); err != nil {
				return nil, fmt.Errorf("uichecks: palette %s %s: %w", id, mode, err)
			}
			if record == nil {
				return nil, fmt.Errorf("uichecks: palette %s %s is null", id, mode)
			}
			tokens := maps.Clone(base)
			for name, value := range record {
				tokens[strings.TrimPrefix(name, "--")] = value
			}
			themes = append(themes, theme{id + " " + mode, tokens})
		}
	}
	return themes, nil
}

// Contrast reads the colour tokens of every theme and finds the pairs below their floor. A pair that
// no theme defines, or whose floor no colours can miss, is an error.
func Contrast(o ContrastOptions) ([]Violation, error) {
	if o.AppRoot == "" || o.Stylesheet == "" || len(o.Pairs) == 0 {
		return nil, errors.New("uichecks: Contrast needs AppRoot, Stylesheet and Pairs")
	}
	cssPath := under(o.AppRoot, o.Stylesheet)
	css, err := readText(cssPath)
	if err != nil {
		return nil, err
	}
	var palettes map[string]map[string]json.RawMessage
	if o.Palettes != "" {
		text, err := readText(under(o.AppRoot, o.Palettes))
		if err != nil {
			return nil, err
		}
		if err := json.Unmarshal([]byte(text), &palettes); err != nil {
			return nil, fmt.Errorf("uichecks: %s: %w", o.Palettes, err)
		}
		if palettes == nil {
			return nil, fmt.Errorf("uichecks: %s is null", o.Palettes)
		}
	}
	themes, err := extractThemes(css, palettes)
	if err != nil {
		return nil, err
	}
	found := &collector{root: o.AppRoot}
	checked := make([]bool, len(o.Pairs))
	for _, t := range themes {
		for i, pair := range o.Pairs {
			f, b := t.tokens[pair.Foreground], t.tokens[pair.Background]
			if f == "" || b == "" {
				continue
			}
			checked[i] = true
			foreground, ok := parseCSSColor(f)
			if !ok {
				return nil, fmt.Errorf("check-contrast: cannot parse colour %s", f)
			}
			background, ok := parseCSSColor(b)
			if !ok {
				return nil, fmt.Errorf("check-contrast: cannot parse colour %s", b)
			}
			if r := contrastRatio(foreground, background); r+1e-9 < pair.Floor {
				found.add(cssPath, 0, "contrast-below-floor", fmt.Sprintf("%-16s %-28s %s(%s) on %s(%s) = %.2f:1, need %s:1",
					t.name, pair.What, pair.Foreground, f, pair.Background, b, r, number(pair.Floor)))
			}
		}
	}
	for i, pair := range o.Pairs {
		if !(pair.Floor > 1) {
			return nil, fmt.Errorf("uichecks: pair %q has a floor that can never fail", pair.What)
		}
		if !checked[i] {
			return nil, fmt.Errorf("uichecks: no theme defines both %s and %s", pair.Foreground, pair.Background)
		}
	}
	return found.violations, nil
}
