package uichecks

import (
	"errors"
	"regexp"
	"strings"
)

var (
	motionStyleKey = regexp.MustCompile(`\b(transition|transitionProperty|transitionDuration|transitionTimingFunction|transitionDelay|animation|animationName|animationDuration|animationIterationCount|animationTimingFunction|animationDelay|animationPlayState)` + jsS + `*:`)
	motionOptOut   = regexp.MustCompile(`motion-gate-allow:` + jsS + `*(` + jsDot + `+)`)
	bareSelector   = regexp.MustCompile(`(^|[,{` + jsSpaceChars + `])\*(` + jsS + `*[,{])`)
	declaration    = regexp.MustCompile(`(?:function` + jsS + `+([A-Za-z_$][\w$]*)` + jsS + `*\(|const` + jsS + `+([A-Za-z_$][\w$]*)` + jsS + `*=` + jsS + `*(?:\([^)]*\)|[A-Za-z_$][\w$]*)` + jsS + `*=>)`)
	clampedProps   = []string{"animation-duration", "animation-iteration-count", "transition-duration", "scroll-behavior"}
)

const reducedMotionQuery = "@media (prefers-reduced-motion: reduce)"

func closingBrace(text string, from, depth int) (int, int) {
	i := from
	for ; i < len(text) && depth > 0; i++ {
		if text[i] == '{' {
			depth++
		} else if text[i] == '}' {
			depth--
		}
	}
	return i, depth
}

func reducedMotionBlock(found *collector, cssPath, css string) {
	media := strings.Index(css, reducedMotionQuery)
	if media < 0 {
		found.add(cssPath, 0, "missing-reduced-motion-block", "no global prefers-reduced-motion: reduce block")
		return
	}
	block := ""
	if open := strings.IndexByte(css[media:], '{'); open >= 0 {
		if end, depth := closingBrace(css, media+open+1, 1); depth == 0 {
			block = css[media:end]
		}
	}
	line := lineAt(css, media)

	selectorPart := ""
	if block != "" {
		first := strings.IndexByte(block, '{')
		second := strings.IndexByte(block[first+1:], '{')
		if second < 0 {
			selectorPart = block[:len(block)-1]
		} else {
			selectorPart = block[:first+1+second]
		}
	}
	for _, selector := range []string{"*::before", "*::after"} {
		if !strings.Contains(selectorPart, selector) {
			found.add(cssPath, line, "reduced-motion-selector-gap", "block does not target "+selector)
		}
	}
	if !bareSelector.MatchString(selectorPart) {
		found.add(cssPath, line, "reduced-motion-selector-gap", "block does not target the bare * selector")
	}
	for _, prop := range clampedProps {
		if !regexp.MustCompile(prop + jsS + `*:`).MatchString(block) {
			found.add(cssPath, line, "reduced-motion-property-gap", "block does not clamp "+prop)
		}
	}
}

func selfSchedule(name string) *regexp.Regexp {
	boundary := `\b`
	if strings.HasSuffix(name, "$") {
		boundary = `(?:[^\w$]|$)`
	}
	return regexp.MustCompile(`setTimeout` + jsS + `*\(` + jsS + `*` + regexp.QuoteMeta(name) + boundary)
}

// Motion checks the stylesheet's reduced-motion block and finds motion in the sources that the block
// cannot reach. A source pattern that matches nothing is an error.
func Motion(o MotionOptions) ([]Violation, error) {
	if o.AppRoot == "" {
		return nil, errors.New("uichecks: Motion needs AppRoot")
	}
	found := &collector{root: o.AppRoot}
	if !o.SourcesOnly {
		cssPath := under(o.AppRoot, orDefault(o.Stylesheet, defaultStylesheet))
		css, err := readText(cssPath)
		if err != nil {
			return nil, err
		}
		reducedMotionBlock(found, cssPath, css)
	}

	files, err := sourceFiles(o.AppRoot, orDefault(o.Sources, defaultSources))
	if err != nil {
		return nil, err
	}
	for _, file := range files {
		src, err := readText(file)
		if err != nil {
			return nil, err
		}
		lines := strings.Split(src, "\n")
		report := func(index int, rule, detail string) {
			line := lineAt(src, index)
			if reason, has := optOutNear(motionOptOut, lines, line-1); has {
				if reason = jsTrim(reason); reason != "" {
					if o.Allowed != nil {
						o.Allowed(Violation{File: relative(o.AppRoot, file), Line: line, Rule: rule, Detail: reason})
					}
					return
				}
			}
			found.add(file, line, rule, detail)
		}

		const style = "style={{"
		for from := 0; ; {
			open := strings.Index(src[from:], style)
			if open < 0 {
				break
			}
			open += from
			bodyStart := open + len(style)
			end, _ := closingBrace(src, bodyStart, 2)
			if motionStyleKey.MatchString(src[bodyStart:max(bodyStart, end-2)]) {
				report(open, "inline-motion-style", "inline style={{ ... }} sets transition/animation — the reduced-motion clamp cannot reach it")
			}
			from = end
		}

		for _, m := range declaration.FindAllStringSubmatchIndex(src, -1) {
			group := 2
			if m[group] < 0 {
				group = 4
			}
			name := src[m[group]:m[group+1]]
			brace := strings.IndexByte(src[m[1]-1:], '{')
			if brace < 0 {
				continue
			}
			brace += m[1] - 1
			end, _ := closingBrace(src, brace+1, 1)
			if selfSchedule(name).MatchString(src[brace:end]) {
				report(m[0], "setTimeout-animation-loop", name+" re-schedules itself via setTimeout — bypasses the CSS reduced-motion clamp")
			}
		}
	}
	return found.violations, nil
}
