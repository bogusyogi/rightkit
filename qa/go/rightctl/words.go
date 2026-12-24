package rightctl

// Picking a word to search for out of what a page shows, and reading addresses out of it.

import (
	"regexp"
	"slices"
	"strings"
	"unicode"
)

// AllContain reports whether there is at least one row and every row holds word, in either case.
func AllContain(rows []string, word string) bool {
	word = strings.ToLower(word)
	return len(rows) > 0 && !slices.ContainsFunc(rows, func(r string) bool { return !strings.Contains(strings.ToLower(r), word) })
}

// PlainWords are the words of text that are letters only, at least five of them. A word that runs on into digits is
// none: a whole-word search would not find its letters.
func PlainWords(text string) []string {
	words := strings.FieldsFunc(text, func(r rune) bool { return !unicode.IsLetter(r) && !unicode.IsNumber(r) })
	return slices.DeleteFunc(words, func(w string) bool {
		return len([]rune(w)) < 5 || strings.ContainsFunc(w, unicode.IsNumber)
	})
}

// WordFrom is a word of one of the names that not every row holds, so a search box that does nothing cannot pass for
// one that found it. "" when there is none.
func WordFrom(names, rows []string) string {
	for _, name := range names {
		for _, w := range PlainWords(name) {
			if !AllContain(rows, w) {
				return w
			}
		}
	}
	return ""
}

var address = regexp.MustCompile(`[^\s<>,;:"()]+@[^\s<>,;:"()]+`)

// Addresses are the mail addresses in text, in lower case.
func Addresses(text string) []string { return address.FindAllString(strings.ToLower(text), -1) }

// SameSet compares two lists without order or repeats.
func SameSet(a, b []string) bool {
	clean := func(s []string) []string {
		s = slices.Clone(s)
		slices.Sort(s)
		return slices.Compact(s)
	}
	return slices.Equal(clean(a), clean(b))
}

// Without is list minus everything in drop.
func Without(list, drop []string) []string {
	return slices.DeleteFunc(slices.Clone(list), func(s string) bool { return slices.Contains(drop, s) })
}
