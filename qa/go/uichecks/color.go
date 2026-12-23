package uichecks

import (
	"math"
	"regexp"
	"strconv"
	"strings"
)

type rgba struct{ r, g, b, a float64 }

var (
	white        = rgba{255, 255, 255, 1}
	hexDigits    = regexp.MustCompile(`^[0-9a-f]+$`)
	colourCall   = regexp.MustCompile(`^([a-z]+)\((` + jsDot + `*)\)$`)
	decimalValue = regexp.MustCompile(`^[+-]?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?$`)
	radixValue   = regexp.MustCompile(`^0([xX][0-9a-fA-F]+|[oO][0-7]+|[bB][01]+)$`)
)

func jsNumber(text string) (float64, bool) {
	t := jsTrim(text)
	switch {
	case t == "":
		return 0, true
	case decimalValue.MatchString(t):
		value, err := strconv.ParseFloat(t, 64)
		return value, err == nil
	case radixValue.MatchString(t):
		value, err := strconv.ParseUint(t, 0, 64)
		return float64(value), err == nil
	}
	return 0, false
}

func scaled(token string, scale float64) (float64, bool) {
	t := jsTrim(token)
	if t == "" {
		return 0, false
	}
	factor := 1.0
	if body, percent := strings.CutSuffix(t, "%"); percent {
		t, factor = body, scale/100
	}
	value, ok := jsNumber(t)
	if !ok {
		return 0, false
	}
	return math.Min(scale, math.Max(0, value*factor)), true
}

func parseCSSColor(text string) (rgba, bool) {
	t := strings.ToLower(jsTrim(text))
	if t == "transparent" {
		return rgba{}, true
	}
	if hex, is := strings.CutPrefix(t, "#"); is {
		return parseHex(hex)
	}
	m := colourCall.FindStringSubmatch(t)
	if m == nil {
		return rgba{}, false
	}
	function := m[1]
	split := strings.Split(m[2], "/")
	parts := strings.FieldsFunc(split[0], func(r rune) bool { return r == ',' || isJSSpace(r) })
	hasAlpha := len(split) > 1
	isRGB := function == "rgb" || function == "rgba"
	var channels []string
	alphaToken, scale := "", 255.0
	switch {
	case isRGB && (len(parts) == 3 || len(parts) == 4):
		if hasAlpha && len(parts) == 4 {
			return rgba{}, false
		}
		channels = parts[:3]
		if !hasAlpha && len(parts) == 4 {
			hasAlpha, alphaToken = true, parts[3]
		} else if hasAlpha {
			alphaToken = split[1]
		}
	case function == "color" && len(parts) == 4 && parts[0] == "srgb":
		channels, scale = parts[1:], 1
		if hasAlpha {
			alphaToken = split[1]
		}
	default:
		return rgba{}, false
	}
	alpha := 1.0
	if hasAlpha {
		value, ok := scaled(alphaToken, 1)
		if !ok {
			return rgba{}, false
		}
		alpha = value
	}
	var values [3]float64
	for i, token := range channels {
		value, ok := scaled(token, scale)
		if !ok {
			return rgba{}, false
		}
		values[i] = value * (255 / scale)
	}
	return rgba{values[0], values[1], values[2], alpha}, true
}

func parseHex(hex string) (rgba, bool) {
	if !hexDigits.MatchString(hex) {
		return rgba{}, false
	}
	width := 2
	switch len(hex) {
	case 3, 4:
		width = 1
	case 6, 8:
	default:
		return rgba{}, false
	}
	values := [4]float64{0, 0, 0, 255}
	for i := 0; i < len(hex)/width; i++ {
		value, err := strconv.ParseUint(hex[i*width:(i+1)*width], 16, 8)
		if err != nil {
			return rgba{}, false
		}
		if width == 1 {
			value *= 17
		}
		values[i] = float64(value)
	}
	return rgba{values[0], values[1], values[2], values[3] / 255}, true
}

func compositeOver(top, below rgba) rgba {
	a := top.a + below.a*(1-top.a)
	if a <= 0 {
		return rgba{}
	}
	mix := func(f, b float64) float64 { return (f*top.a + b*below.a*(1-top.a)) / a }
	return rgba{mix(top.r, below.r), mix(top.g, below.g), mix(top.b, below.b), a}
}

func relativeLuminance(c rgba) float64 {
	linear := func(v float64) float64 {
		s := v / 255
		if s <= 0.03928 {
			return s / 12.92
		}
		return math.Pow((s+0.055)/1.055, 2.4)
	}
	return 0.2126*linear(c.r) + 0.7152*linear(c.g) + 0.0722*linear(c.b)
}

func contrastRatio(foreground, background rgba) float64 {
	back := compositeOver(background, white)
	x, y := relativeLuminance(compositeOver(foreground, back)), relativeLuminance(back)
	return (math.Max(x, y) + 0.05) / (math.Min(x, y) + 0.05)
}
