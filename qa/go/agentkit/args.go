package agentkit

import (
	"fmt"
	"strconv"
	"strings"
)

type argSpec struct {
	values map[string]bool
	multi  map[string]bool
	bools  map[string]bool
}

type parsed struct {
	positional []string
	values     map[string]string
	lists      map[string][]string
	flags      map[string]bool
}

func (p parsed) has(name string) bool {
	_, ok := p.values[name]
	return ok
}

func (p parsed) float(name string, fallback float64) (float64, error) {
	value, ok := p.values[name]
	if !ok {
		return fallback, nil
	}
	number, err := strconv.ParseFloat(value, 64)
	if err != nil {
		return 0, fmt.Errorf("argument %s: invalid float value: '%s'", name, value)
	}
	return number, nil
}

func (p parsed) integer(name string, fallback int) (int, error) {
	value, ok := p.values[name]
	if !ok {
		return fallback, nil
	}
	number, err := strconv.Atoi(value)
	if err != nil {
		return 0, fmt.Errorf("argument %s: invalid int value: '%s'", name, value)
	}
	return number, nil
}

func parseArguments(spec argSpec, args []string) (parsed, error) {
	out := parsed{values: map[string]string{}, lists: map[string][]string{}, flags: map[string]bool{}}
	for i := 0; i < len(args); i++ {
		arg := args[i]
		if !strings.HasPrefix(arg, "--") {
			out.positional = append(out.positional, arg)
			continue
		}
		name, inline, hasInline := strings.Cut(arg, "=")
		switch {
		case spec.bools[name]:
			out.flags[name] = true
		case spec.multi[name]:
			var values []string
			if hasInline {
				values = append(values, inline)
			}
			for i+1 < len(args) && !strings.HasPrefix(args[i+1], "--") {
				i++
				values = append(values, args[i])
			}
			out.lists[name] = append(out.lists[name], values...)
		case spec.values[name]:
			value := inline
			if !hasInline {
				if i+1 >= len(args) {
					return out, fmt.Errorf("argument %s: expected one argument", name)
				}
				i++
				value = args[i]
			}
			out.values[name] = value
		default:
			return out, fmt.Errorf("unrecognized arguments: %s", arg)
		}
	}
	return out, nil
}
