package canonicaleval

import (
	"errors"
	"regexp"
	"strings"
)

var tagPattern = regexp.MustCompile(`<[^>]+>`)

func Normalize(text string) string {
	text = strings.ToLower(strings.ReplaceAll(text, "\u0130", "i\u0307"))
	text = tagPattern.ReplaceAllString(text, " ")
	text = strings.Map(func(r rune) rune {
		if (r >= 'a' && r <= 'z') || (r >= '0' && r <= '9') {
			return r
		}
		return ' '
	}, text)
	return strings.Join(strings.Fields(text), " ")
}

type pair struct {
	ref string
	hyp string
}

func wordErrorRate(pairs []pair) (float64, error) {
	edits, words := 0, 0
	for _, p := range pairs {
		if p.ref == "" {
			return 0, errors.New("one or more references are empty strings")
		}
		ref := strings.Fields(p.ref)
		edits += editDistance(ref, strings.Fields(p.hyp))
		words += len(ref)
	}
	if words == 0 {
		return 0, errors.New("no reference words to score")
	}
	return float64(edits) / float64(words), nil
}

func editDistance(ref, hyp []string) int {
	row := make([]int, len(hyp)+1)
	for j := range row {
		row[j] = j
	}
	for i, word := range ref {
		diagonal := row[0]
		row[0] = i + 1
		for j, other := range hyp {
			cost := diagonal
			if word != other {
				cost++
			}
			diagonal = row[j+1]
			row[j+1] = min(cost, row[j]+1, row[j+1]+1)
		}
	}
	return row[len(hyp)]
}
