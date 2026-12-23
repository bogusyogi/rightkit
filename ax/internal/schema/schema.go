// Package schema validates a decoded JSON value against a JSON Schema
// 2020-12 document, using the standard library only.
//
// Valid answers "did a keyword this package implements reject the value". A
// keyword it does not implement, a pattern Go's regexp cannot compile, or a
// $ref it cannot resolve inside the given schema is never skipped silently:
// it is listed in Unsupported, and a caller that reports conformance must then
// say "unproven", not "pass".
//
// Values are what encoding/json decodes into `any`: map[string]any, []any,
// string, float64, bool and nil.
package schema

import (
	"encoding/json"
	"fmt"
	"math"
	"net/url"
	"regexp"
	"sort"
	"strings"
	"unicode/utf8"
)

// Result is the outcome of one validation.
type Result struct {
	Valid       bool     `json:"valid"`
	Errors      []string `json:"errors"`
	Unsupported []string `json:"unsupported"`
}

// Proven reports whether the value passed and every keyword was checked.
func (r Result) Proven() bool { return r.Valid && len(r.Unsupported) == 0 }

var annotations = set(
	"$schema", "$id", "$comment", "$defs", "definitions", "$anchor", "title", "description", "default", "examples",
	"deprecated", "readOnly", "writeOnly", "format", "contentEncoding", "contentMediaType", "contentSchema",
)

var assertions = set(
	"$ref", "type", "const", "enum", "allOf", "anyOf", "oneOf", "not", "if", "then", "else",
	"minLength", "maxLength", "pattern", "minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum", "multipleOf",
	"minItems", "maxItems", "uniqueItems", "items", "prefixItems", "contains", "minContains", "maxContains",
	"properties", "required", "additionalProperties", "patternProperties", "propertyNames", "minProperties", "maxProperties",
	"dependentRequired", "dependentSchemas",
)

func set(names ...string) map[string]bool {
	out := make(map[string]bool, len(names))
	for _, name := range names {
		out[name] = true
	}
	return out
}

// DeepEqual compares two decoded JSON values.
func DeepEqual(left, right any) bool {
	switch l := left.(type) {
	case nil:
		return right == nil
	case bool:
		r, ok := right.(bool)
		return ok && l == r
	case string:
		r, ok := right.(string)
		return ok && l == r
	case float64:
		r, ok := right.(float64)
		return ok && l == r
	case []any:
		r, ok := right.([]any)
		if !ok || len(l) != len(r) {
			return false
		}
		for i := range l {
			if !DeepEqual(l[i], r[i]) {
				return false
			}
		}
		return true
	case map[string]any:
		r, ok := right.(map[string]any)
		if !ok || len(l) != len(r) {
			return false
		}
		for key, value := range l {
			other, present := r[key]
			if !present || !DeepEqual(value, other) {
				return false
			}
		}
		return true
	}
	return false
}

func matchesType(value any, name string) bool {
	switch name {
	case "string":
		_, ok := value.(string)
		return ok
	case "number":
		_, ok := value.(float64)
		return ok
	case "integer":
		n, ok := value.(float64)
		return ok && n == math.Trunc(n) && !math.IsInf(n, 0)
	case "boolean":
		_, ok := value.(bool)
		return ok
	case "null":
		return value == nil
	case "array":
		_, ok := value.([]any)
		return ok
	case "object":
		_, ok := value.(map[string]any)
		return ok
	}
	return true
}

func findAnchor(node any, anchor string) (any, bool) {
	switch n := node.(type) {
	case map[string]any:
		if name, ok := n["$anchor"].(string); ok && name == anchor {
			return n, true
		}
		for _, key := range sortedKeys(n) {
			if found, ok := findAnchor(n[key], anchor); ok {
				return found, true
			}
		}
	case []any:
		for _, item := range n {
			if found, ok := findAnchor(item, anchor); ok {
				return found, true
			}
		}
	}
	return nil, false
}

// resolveRef resolves a reference that stays inside root.
func resolveRef(ref string, root any) (any, bool) {
	base, fragment, _ := strings.Cut(ref, "#")
	if base != "" {
		rootMap, _ := root.(map[string]any)
		if id, _ := rootMap["$id"].(string); id != base {
			return nil, false
		}
	}
	if fragment == "" {
		return root, true
	}
	if !strings.HasPrefix(fragment, "/") {
		return findAnchor(root, fragment)
	}
	node := root
	for _, part := range strings.Split(fragment[1:], "/") {
		key, err := url.PathUnescape(part)
		if err != nil {
			return nil, false
		}
		key = strings.ReplaceAll(strings.ReplaceAll(key, "~1", "/"), "~0", "~")
		switch n := node.(type) {
		case map[string]any:
			next, ok := n[key]
			if !ok {
				return nil, false
			}
			node = next
		case []any:
			index := -1
			if _, err := fmt.Sscanf(key, "%d", &index); err != nil || index < 0 || index >= len(n) {
				return nil, false
			}
			node = n[index]
		default:
			return nil, false
		}
	}
	return node, true
}

func sortedKeys(m map[string]any) []string {
	keys := make([]string, 0, len(m))
	for key := range m {
		keys = append(keys, key)
	}
	sort.Strings(keys)
	return keys
}

func compact(value any) string {
	data, err := json.Marshal(value)
	if err != nil {
		return fmt.Sprint(value)
	}
	return string(data)
}

type validator struct {
	root        any
	unsupported map[string]bool
	patterns    map[string]*regexp.Regexp
}

func (v *validator) matches(pattern, text string) bool {
	compiled, seen := v.patterns[pattern]
	if !seen {
		compiled, _ = regexp.Compile(pattern)
		v.patterns[pattern] = compiled
	}
	if compiled == nil {
		v.unsupported["pattern "+pattern] = true
		return true
	}
	return compiled.MatchString(text)
}

func number(schema map[string]any, key string) (float64, bool) {
	n, ok := schema[key].(float64)
	return n, ok
}

func list(schema map[string]any, key string) []any {
	items, _ := schema[key].([]any)
	return items
}

// check returns the errors of one value against one schema. active holds the
// references being followed at this same value, so a self-reference that
// consumes nothing ends as unsupported instead of recursing forever.
func (v *validator) check(current any, schemaNode any, path string, active []string) []string {
	switch s := schemaNode.(type) {
	case nil:
		return nil
	case bool:
		if s {
			return nil
		}
		return []string{path + ": schema forbids value"}
	case map[string]any:
		return v.checkObjectSchema(current, s, path, active)
	}
	v.unsupported[path+": schema is not an object or boolean"] = true
	return nil
}

func (v *validator) checkObjectSchema(current any, schema map[string]any, path string, active []string) []string {
	var errors []string
	passes := func(sub any) bool { return len(v.check(current, sub, path, active)) == 0 }
	for key := range schema {
		if !annotations[key] && !assertions[key] {
			v.unsupported[key] = true
		}
	}

	if raw, present := schema["$ref"]; present {
		ref, isString := raw.(string)
		target, found := resolveRef(ref, v.root)
		looping := false
		for _, seen := range active {
			if seen == ref {
				looping = true
			}
		}
		if !isString || !found || looping {
			v.unsupported["$ref "+compact(raw)] = true
		} else {
			errors = append(errors, v.check(current, target, path, append(append([]string{}, active...), ref))...)
		}
	}
	if want, present := schema["const"]; present && !DeepEqual(current, want) {
		errors = append(errors, fmt.Sprintf("%s: expected const %s", path, compact(want)))
	}
	if _, present := schema["enum"]; present {
		found := false
		for _, entry := range list(schema, "enum") {
			if DeepEqual(current, entry) {
				found = true
				break
			}
		}
		if !found {
			errors = append(errors, path+": value not in enum")
		}
	}
	if raw, present := schema["type"]; present {
		var types []string
		switch t := raw.(type) {
		case string:
			types = []string{t}
		case []any:
			for _, item := range t {
				if name, ok := item.(string); ok {
					types = append(types, name)
				}
			}
		}
		matched := false
		for _, name := range types {
			if matchesType(current, name) {
				matched = true
				break
			}
		}
		if !matched {
			return append(errors, fmt.Sprintf("%s: expected type %s", path, strings.Join(types, "|")))
		}
	}
	for _, sub := range list(schema, "allOf") {
		errors = append(errors, v.check(current, sub, path, active)...)
	}
	if branches, present := schema["anyOf"].([]any); present {
		matched := false
		for _, sub := range branches {
			if passes(sub) {
				matched = true
				break
			}
		}
		if !matched {
			errors = append(errors, path+": matches no anyOf branch")
		}
	}
	if branches, present := schema["oneOf"].([]any); present {
		count := 0
		for _, sub := range branches {
			if passes(sub) {
				count++
			}
		}
		if count != 1 {
			errors = append(errors, fmt.Sprintf("%s: matches %d oneOf branches, expected exactly 1", path, count))
		}
	}
	if sub, present := schema["not"]; present && passes(sub) {
		errors = append(errors, path+": matches a schema it must not match")
	}
	if condition, present := schema["if"]; present {
		branch := "else"
		if passes(condition) {
			branch = "then"
		}
		if sub, has := schema[branch]; has {
			errors = append(errors, v.check(current, sub, path, active)...)
		}
	}

	switch value := current.(type) {
	case string:
		length := float64(utf8.RuneCountInString(value))
		if min, ok := number(schema, "minLength"); ok && length < min {
			errors = append(errors, fmt.Sprintf("%s: shorter than minLength %v", path, min))
		}
		if max, ok := number(schema, "maxLength"); ok && length > max {
			errors = append(errors, fmt.Sprintf("%s: longer than maxLength %v", path, max))
		}
		if pattern, ok := schema["pattern"].(string); ok && !v.matches(pattern, value) {
			errors = append(errors, fmt.Sprintf("%s: pattern mismatch (%s)", path, pattern))
		}
	case float64:
		if min, ok := number(schema, "minimum"); ok && value < min {
			errors = append(errors, fmt.Sprintf("%s: below minimum %v", path, min))
		}
		if max, ok := number(schema, "maximum"); ok && value > max {
			errors = append(errors, fmt.Sprintf("%s: above maximum %v", path, max))
		}
		if min, ok := number(schema, "exclusiveMinimum"); ok && !(value > min) {
			errors = append(errors, fmt.Sprintf("%s: not above exclusiveMinimum %v", path, min))
		}
		if max, ok := number(schema, "exclusiveMaximum"); ok && !(value < max) {
			errors = append(errors, fmt.Sprintf("%s: not below exclusiveMaximum %v", path, max))
		}
		if step, ok := number(schema, "multipleOf"); ok && step != 0 {
			quotient := value / step
			if math.Abs(quotient-math.Round(quotient)) > 1e-9 {
				errors = append(errors, fmt.Sprintf("%s: not a multiple of %v", path, step))
			}
		}
	case []any:
		errors = append(errors, v.checkArray(value, schema, path)...)
	case map[string]any:
		errors = append(errors, v.checkObject(value, schema, path, active)...)
	}
	return errors
}

func (v *validator) checkArray(value []any, schema map[string]any, path string) []string {
	var errors []string
	if min, ok := number(schema, "minItems"); ok && float64(len(value)) < min {
		errors = append(errors, fmt.Sprintf("%s: fewer than minItems %v", path, min))
	}
	if max, ok := number(schema, "maxItems"); ok && float64(len(value)) > max {
		errors = append(errors, fmt.Sprintf("%s: more than maxItems %v", path, max))
	}
	if unique, _ := schema["uniqueItems"].(bool); unique {
	outer:
		for i := range value {
			for j := 0; j < i; j++ {
				if DeepEqual(value[i], value[j]) {
					errors = append(errors, path+": duplicate item violates uniqueItems")
					break outer
				}
			}
		}
	}
	prefix := list(schema, "prefixItems")
	items, hasItems := schema["items"]
	for index, item := range value {
		itemPath := fmt.Sprintf("%s[%d]", path, index)
		if index < len(prefix) {
			errors = append(errors, v.check(item, prefix[index], itemPath, nil)...)
		} else if hasItems {
			errors = append(errors, v.check(item, items, itemPath, nil)...)
		}
	}
	if contains, present := schema["contains"]; present {
		count := 0
		for index, item := range value {
			if len(v.check(item, contains, fmt.Sprintf("%s[%d]", path, index), nil)) == 0 {
				count++
			}
		}
		min := 1.0
		if declared, ok := number(schema, "minContains"); ok {
			min = declared
		}
		if float64(count) < min {
			errors = append(errors, fmt.Sprintf("%s: contains %d matching items, expected at least %v", path, count, min))
		}
		if max, ok := number(schema, "maxContains"); ok && float64(count) > max {
			errors = append(errors, fmt.Sprintf("%s: contains %d matching items, expected at most %v", path, count, max))
		}
	}
	return errors
}

func (v *validator) checkObject(value map[string]any, schema map[string]any, path string, active []string) []string {
	var errors []string
	keys := sortedKeys(value)
	properties, _ := schema["properties"].(map[string]any)
	patterns, _ := schema["patternProperties"].(map[string]any)
	patternKeys := sortedKeys(patterns)
	additional, hasAdditional := schema["additionalProperties"]
	propertyNames, hasPropertyNames := schema["propertyNames"]

	if min, ok := number(schema, "minProperties"); ok && float64(len(keys)) < min {
		errors = append(errors, fmt.Sprintf("%s: fewer than minProperties %v", path, min))
	}
	if max, ok := number(schema, "maxProperties"); ok && float64(len(keys)) > max {
		errors = append(errors, fmt.Sprintf("%s: more than maxProperties %v", path, max))
	}
	for _, raw := range list(schema, "required") {
		name, _ := raw.(string)
		if _, present := value[name]; !present {
			errors = append(errors, fmt.Sprintf("%s: missing required property %s", path, name))
		}
	}
	for _, key := range keys {
		childPath := path + "." + key
		declared := false
		if sub, present := properties[key]; present {
			declared = true
			errors = append(errors, v.check(value[key], sub, childPath, nil)...)
		}
		for _, pattern := range patternKeys {
			if v.matches(pattern, key) {
				declared = true
				errors = append(errors, v.check(value[key], patterns[pattern], childPath, nil)...)
			}
		}
		if !declared && hasAdditional {
			if allowed, isBool := additional.(bool); isBool && !allowed {
				errors = append(errors, fmt.Sprintf("%s: unexpected property %s", path, key))
			} else {
				errors = append(errors, v.check(value[key], additional, childPath, nil)...)
			}
		}
		if hasPropertyNames {
			errors = append(errors, v.check(key, propertyNames, childPath+" (name)", nil)...)
		}
	}
	if dependent, ok := schema["dependentRequired"].(map[string]any); ok {
		for _, key := range sortedKeys(dependent) {
			if _, present := value[key]; !present {
				continue
			}
			needed, _ := dependent[key].([]any)
			for _, raw := range needed {
				name, _ := raw.(string)
				if _, present := value[name]; !present {
					errors = append(errors, fmt.Sprintf("%s: %s requires property %s", path, key, name))
				}
			}
		}
	}
	if dependent, ok := schema["dependentSchemas"].(map[string]any); ok {
		for _, key := range sortedKeys(dependent) {
			if _, present := value[key]; present {
				errors = append(errors, v.check(value, dependent[key], path, active)...)
			}
		}
	}
	return errors
}

// Validate checks value against root, a decoded JSON Schema document.
func Validate(value any, root any) Result {
	v := &validator{root: root, unsupported: map[string]bool{}, patterns: map[string]*regexp.Regexp{}}
	errors := v.check(value, root, "$", nil)
	unsupported := make([]string, 0, len(v.unsupported))
	for name := range v.unsupported {
		unsupported = append(unsupported, name)
	}
	sort.Strings(unsupported)
	if errors == nil {
		errors = []string{}
	}
	return Result{Valid: len(errors) == 0, Errors: errors, Unsupported: unsupported}
}

// Decode parses JSON text into the value shape Validate expects.
func Decode(data []byte) (any, error) {
	var value any
	if err := json.Unmarshal(data, &value); err != nil {
		return nil, err
	}
	return value, nil
}
