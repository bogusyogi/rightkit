// Package redact removes credential-shaped text before it reaches a report.
// It is a heuristic over known shapes, not a proof that no secret remains.
package redact

import "regexp"

var wholeMatch = []*regexp.Regexp{
	regexp.MustCompile(`\bsk-[A-Za-z0-9_-]{6,}\b`),
	regexp.MustCompile(`(?i)\bBearer\s+[A-Za-z0-9._-]+\b`),
	regexp.MustCompile(`\bAKIA[0-9A-Z]{16}\b`),
	regexp.MustCompile(`\bghp_[A-Za-z0-9]{20,}\b`),
	regexp.MustCompile(`\bgho_[A-Za-z0-9]{20,}\b`),
	regexp.MustCompile(`\bghs_[A-Za-z0-9]{20,}\b`),
	regexp.MustCompile(`\bgithub_pat_[A-Za-z0-9_]{20,}\b`),
	regexp.MustCompile(`\bxox[baprs]-[A-Za-z0-9-]{10,}\b`),
	regexp.MustCompile(`\bAIza[A-Za-z0-9_-]{20,}\b`),
	regexp.MustCompile(`\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b`),
	regexp.MustCompile(`-----BEGIN(?: [A-Z]+)? PRIVATE KEY-----[\s\S]*?-----END(?: [A-Z]+)? PRIVATE KEY-----`),
}

// The label ("token=") is kept; only the value after it is replaced.
var keyValue = regexp.MustCompile(`(?i)\b((?:api[_-]?key|secret|token|password|passwd)\s*[:=]\s*)["']?[A-Za-z0-9._-]{8,}["']?`)

// Text returns value with every credential-shaped substring replaced.
func Text(value string) string {
	if value == "" {
		return value
	}
	for _, pattern := range wholeMatch {
		value = pattern.ReplaceAllString(value, "[REDACTED]")
	}
	return keyValue.ReplaceAllString(value, "${1}[REDACTED]")
}

// ContainsSecret reports whether value holds any credential-shaped substring.
func ContainsSecret(value string) bool {
	if value == "" {
		return false
	}
	for _, pattern := range wholeMatch {
		if pattern.MatchString(value) {
			return true
		}
	}
	return keyValue.MatchString(value)
}
