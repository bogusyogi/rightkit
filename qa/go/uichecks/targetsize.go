package uichecks

import (
	"errors"
	"fmt"
	"math"
	"regexp"
	"strconv"
	"strings"
)

var (
	targetOptOut    = regexp.MustCompile(`target-size-gate-allow:` + jsS + `*(` + jsDot + `+)`)
	commentClose    = regexp.MustCompile(jsS + `*\*/\}?` + jsS + `*$`)
	anyTag          = regexp.MustCompile(`<([A-Za-z][\w.]*)\b`)
	roleButton      = regexp.MustCompile(`\brole` + jsS + `*=` + jsS + `*["']button["']`)
	interactiveTag  = regexp.MustCompile(`^(button|a|input|select)$`)
	classAttribute  = regexp.MustCompile(`\bclass(?:Name)?` + jsS + `*=` + jsS + `*`)
	classToken      = regexp.MustCompile("[^" + jsSpaceChars + "\"'`{}]+")
	tokenLead       = regexp.MustCompile(`^[^a-zA-Z0-9\[]+`)
	tokenTail       = regexp.MustCompile(`[^a-zA-Z0-9\]%]+$`)
	bracketValue    = regexp.MustCompile(`^\[` + jsDot + `*\]$`)
	pixelValue      = regexp.MustCompile(`^-?([\d.]+)px$`)
	remValue        = regexp.MustCompile(`^-?([\d.]+)rem$`)
	scaleValue      = regexp.MustCompile(`^\d+(\.\d+)?$`)
	leadingNumber   = regexp.MustCompile(`^(\d+(\.\d*)?|\.\d+)`)
	dimensionPrefix = []string{"h-", "w-", "size-", "p-", "py-", "px-", "pt-", "pb-", "pl-", "pr-"}
)

func classAttrText(tag string) string {
	m := classAttribute.FindStringIndex(tag)
	if m == nil || m[1] >= len(tag) {
		return ""
	}
	i := m[1]
	switch opener := tag[i]; opener {
	case '"', '\'':
		end := strings.IndexByte(tag[i+1:], opener)
		if end < 0 {
			return tag[i+1:]
		}
		return tag[i+1 : i+1+end]
	case '{':
		depth := 1
		j := i + 1
		for ; j < len(tag) && depth > 0; j++ {
			if tag[j] == '{' {
				depth++
			} else if tag[j] == '}' {
				depth--
			}
		}
		if j-1 <= i+1 {
			return ""
		}
		return tag[i+1 : j-1]
	}
	return ""
}

func baseUtility(token string) string {
	depth := 0
	lastColon := -1
	for i := 0; i < len(token); i++ {
		switch c := token[i]; {
		case c == '[':
			depth++
		case c == ']':
			depth--
		case c == ':' && depth == 0:
			lastColon = i
		}
	}
	return token[lastColon+1:]
}

func parseLeading(text string) float64 {
	value, err := strconv.ParseFloat(leadingNumber.FindString(text), 64)
	if err != nil {
		return math.NaN()
	}
	return value
}

func scaleToPx(suffix string) (float64, bool) {
	if suffix == "px" {
		return 1, true
	}
	if bracketValue.MatchString(suffix) {
		inner := suffix[1 : len(suffix)-1]
		if m := pixelValue.FindStringSubmatch(inner); m != nil {
			return parseLeading(m[1]), true
		}
		if m := remValue.FindStringSubmatch(inner); m != nil {
			return parseLeading(m[1]) * 16, true
		}
		return 0, false
	}
	if scaleValue.MatchString(suffix) {
		return parseLeading(suffix) * 4, true
	}
	return 0, false
}

func dimensionsFromClasses(text string) (height, width float64, ok bool) {
	set := map[string]float64{}
	boxContent := false
	for _, raw := range classToken.FindAllString(text, -1) {
		token := baseUtility(tokenTail.ReplaceAllString(tokenLead.ReplaceAllString(raw, ""), ""))
		if token == "box-content" {
			boxContent = true
			continue
		}
		for _, prefix := range dimensionPrefix {
			suffix, has := strings.CutPrefix(token, prefix)
			if !has || suffix == "" {
				continue
			}
			if px, known := scaleToPx(suffix); known {
				switch prefix {
				case "p-":
					set["pt-"], set["pb-"], set["pl-"], set["pr-"] = px, px, px, px
				case "py-":
					set["pt-"], set["pb-"] = px, px
				case "px-":
					set["pl-"], set["pr-"] = px, px
				default:
					set[prefix] = px
				}
			}
			break
		}
	}
	height, hasHeight := set["h-"]
	if !hasHeight {
		height, hasHeight = set["size-"]
	}
	width, hasWidth := set["w-"]
	if !hasWidth {
		width, hasWidth = set["size-"]
	}
	if !hasHeight || !hasWidth {
		return 0, 0, false
	}
	if boxContent {
		height += set["pt-"] + set["pb-"]
		width += set["pl-"] + set["pr-"]
	}
	return height, width, true
}

func number(value float64) string { return strconv.FormatFloat(value, 'f', -1, 64) }

// TargetSize finds interactive elements whose size classes resolve below the floor. A source pattern
// that matches nothing is an error.
func TargetSize(o TargetSizeOptions) ([]Violation, error) {
	if o.AppRoot == "" {
		return nil, errors.New("uichecks: TargetSize needs AppRoot")
	}
	floor := o.FloorPx
	if floor == 0 {
		floor = 24
	}
	if !(floor > 0) {
		return nil, fmt.Errorf("uichecks: a floor of %spx can never fail", number(floor))
	}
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
		lines := strings.Split(src, "\n")
		for i, line := range lines {
			m := anyTag.FindStringSubmatchIndex(line)
			if m == nil {
				continue
			}
			tagName := line[m[2]:m[3]]
			tag := openingTagAt(lines, i, m[0])
			isRoleButton := roleButton.MatchString(tag)
			interactive := interactiveTag.MatchString(tagName)
			if !interactive && !isRoleButton {
				continue
			}
			classes := classAttrText(tag)
			if classes == "" {
				continue
			}
			height, width, ok := dimensionsFromClasses(classes)
			if !ok || (height >= floor && width >= floor) {
				continue
			}
			role := ""
			if isRoleButton && !interactive {
				role = ` role="button"`
			}
			violation := Violation{
				File: relative(o.AppRoot, file),
				Line: i + 1,
				Rule: "pointer-target-too-small",
				Detail: fmt.Sprintf("<%s%s> resolves to %sx%spx, below the %sx%spx floor",
					tagName, role, number(width), number(height), number(floor), number(floor)),
			}
			if reason, has := optOutNear(targetOptOut, lines, i); has {
				if reason = jsTrim(commentClose.ReplaceAllString(reason, "")); reason != "" {
					if o.Allowed != nil {
						violation.Detail = reason
						o.Allowed(violation)
					}
					continue
				}
			}
			found.violations = append(found.violations, violation)
		}
	}
	return found.violations, nil
}
