package rundb

import (
	"crypto/sha256"
	"encoding/hex"
	"regexp"
	"slices"
	"strings"
	"sync"
	"unicode/utf8"
)

// pattern is compiled when it is first used: most hook runs redact nothing.
type pattern func() *regexp.Regexp

func lazy(expr string) pattern {
	return sync.OnceValue(func() *regexp.Regexp { return regexp.MustCompile(expr) })
}

// ExcerptLimit is the longest excerpt that may be kept of a failure (D3).
const ExcerptLimit = 2048

// Digest is the SHA-256 of a text, in hex.
func Digest(text string) string {
	sum := sha256.Sum256([]byte(text))
	return hex.EncodeToString(sum[:])
}

// quoted is a value with its quotes. An escaped quote does not end it, the quotes
// may be escaped themselves (JSON inside JSON), and one that is cut off goes on to the end.
const quoted = `"(?:[^"\\]|\\.)*"?|'[^']*'?|\\"(?:[^"\\]|\\\\\\"|\\[^"])*\\"|\\+["'][^"']*["']?`

// begins is the start of a word, also after a line end that is written as \n.
const begins = `(?:\b|\\[nrt])`

var (
	secretName  = lazy(`(?i)\b([\w-]*(?:token|secret|password|passwd|api[_-]?key|credential|authorization|cookie|private[_-]?key)[\w-]*)((?:\\*["'])?\s*[:=]\s*)(?:(?:bearer|basic)\s+)?(` + quoted + `|\S+)`)
	privateKey  = lazy(`(?s)-----BEGIN [^-]*-----.*?(?:-----END [^-]*-----|\z)|(?:[A-Za-z0-9+/=]+(?:\s|\\[nr])+)+-----END [^-]*-----`)
	secretShape = lazy(begins + `(?:gh[pousr]_\w{16,}|github_pat_\w{16,}|gl(?:pat|ptt|dt|rt|cbt|ft|soat|imt|agent)-[\w.-]{16,}|sk-[\w-]{16,}|[rs]k_(?:live|test)_\w{10,}|whsec_\w{16,}` +
		`|xox[abeprs]-[\w-]{10,}|xapp-[\w-]{10,}|(?:AKIA|ASIA|ABIA|ACCA)[A-Z0-9]{12,}|AIza[\w-]{30,}|GOCSPX-[\w-]{16,}|ya29\.[\w-]{16,}|hf_[A-Za-z0-9]{16,}|cio[\w-]{20,}|npm_\w{20,}` +
		`|SG\.[\w-]{16,}\.[\w-]{16,}|eyJ[\w-]{8,}\.[\w-]+(?:\.[\w-]+)?)`)
	ranCommand = lazy("(?i)(command line:|exit successfully:|failed to run(?: custom build command for)?|command failed:?|\\$ ).*")
	header     = lazy(`(?i)\b((?:authorization|cookie)(?:\\*["'])?\s*[:=]\s*).*`)
	flagValue  = lazy(`(?i)(^|[\s"'])(--?[\w-]*(?:token|secret|password|passwd|api[_-]?key|credential|private[_-]?key)[\w-]*)(?:\\*["'])?[\s,]+(` + quoted + `|\S+)`)
	bearer     = lazy(`(?i)` + begins + `(bearer|basic)\s+[\w.~+/=-]{8,}`)
	inURL      = lazy(`(\w+://)[^/\s]+@`)
	urlQuery   = lazy(`(\w+://[^\s?"'` + "`" + `]+)\?[^\s"'` + "`" + `]+`)
	assigned   = lazy(`\b([A-Z][A-Z0-9_]{2,})=(` + quoted + `|\S+)`)
	longCode   = lazy(`\b[A-Za-z0-9+/_-]{40,}={0,2}`)
	personal   = lazy(`(?im)(/Users/|/home/|[A-Z]:\\+Users\\+)(?:[^/\\\s"':]+(?: [^/\\\s"':]+){0,3}([/\\"'])|[^/\\\s"':]+ [^/\\\s"':]+(:|$)|[^/\\\s"']+)`)
	numbers    = lazy(`\b\d+(?:\.\d+)*\b`)
	hexes      = lazy(`\b(?:0x)?[0-9a-f]{8,}\b`)
	paths      = lazy(`(?:[A-Za-z]:)?[/\\][^\s"'` + "`" + `:]*[/\\]([^\s"'` + "`" + `:/\\]+)`)
)

// Redact takes out what may be a secret, a command with its arguments, the value of a variable or the name of an account.
// It knows shapes, not secrets: what looks like none of them stays.
func Redact(text string) string {
	text = privateKey().ReplaceAllString(text, "***")
	text = ranCommand().ReplaceAllString(text, "$1 ***")
	text = inURL().ReplaceAllString(text, "$1***@")
	text = urlQuery().ReplaceAllString(text, "$1?***")
	text = header().ReplaceAllString(text, "$1***")
	text = flagValue().ReplaceAllString(text, "$1$2 ***")
	text = secretName().ReplaceAllString(text, "$1$2***")
	text = bearer().ReplaceAllString(text, "$1 ***")
	text = secretShape().ReplaceAllString(text, "***")
	text = assigned().ReplaceAllString(text, "$1=***")
	text = personal().ReplaceAllString(text, "$1***$2$3")
	return longCode().ReplaceAllStringFunc(text, func(word string) string {
		if !strings.ContainsAny(word, "0123456789") || strings.Contains(word, "/") && !scrambled(word) {
			return word // a long name or a path
		}
		return "***"
	})
}

// scrambled tells a code with a slash in it from a path: it has capitals, and
// its kind of character changes more often than every fourth one.
func scrambled(word string) bool {
	const lower, upper, digit = 1, 2, 3
	was, runs, all, capitals := 0, 0, 0, false
	for _, c := range word {
		is := 0
		switch {
		case c >= 'a' && c <= 'z':
			is = lower
		case c >= 'A' && c <= 'Z':
			is, capitals = upper, true
		case c >= '0' && c <= '9':
			is = digit
		}
		if is != 0 {
			all++
			if is != was && !(was == upper && is == lower) {
				runs++
			}
		}
		was = is
	}
	return capitals && all < 4*runs
}

// SignatureOf is an error without what differs from one time to the next: folders, numbers and codes.
func SignatureOf(line string) string {
	line = paths().ReplaceAllString(Redact(line), "$1")
	return Cut(strings.TrimSpace(numbers().ReplaceAllString(hexes().ReplaceAllString(line, "#"), "#")), 200)
}

// Cut shortens a text to at most this many bytes, never inside a character.
func Cut(text string, most int) string {
	if len(text) <= most {
		return text
	}
	for text = text[:most]; !utf8.ValidString(text); {
		text = text[:len(text)-1]
	}
	return text
}

// Excerpt is the redacted text of a failure, no longer than ExcerptLimit. The
// text is redacted before it is cut, so a cut never leaves half a secret.
func Excerpt(text string) string { return Cut(Redact(text), ExcerptLimit) }

var (
	hasSubcommand = []string{"cargo", "go", "pnpm", "npm", "swift", "xcodebuild", "git", "gh", "gate", "legion", "docker"}
	subcommand    = lazy(`^[a-z][a-z-]*$`)
	programName   = lazy(`^[\w. -]{1,40}$`)
)

// CommandName is the program of a command and, for a program that has them, its
// subcommand (D4): "go test". Arguments are never part of it.
func CommandName(words []string) string {
	if len(words) == 0 {
		return ""
	}
	name := strings.TrimSuffix(words[0][strings.LastIndexAny(words[0], `/\`)+1:], ".exe")
	if len(words) > 1 && slices.Contains(hasSubcommand, name) && subcommand().MatchString(words[1]) {
		name += " " + words[1]
	}
	if !programName().MatchString(name) {
		return "other"
	}
	return name
}
