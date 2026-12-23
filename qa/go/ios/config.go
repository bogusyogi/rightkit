package ios

import "fmt"

// fields reads required config values and keeps the first failure. A value that is missing or of the
// wrong type is an error, never an empty default: an empty list of checks would pass anything.
type fields struct{ err error }

func (f *fields) fail(name, kind string) {
	if f.err == nil {
		f.err = fmt.Errorf("%s must be %s", name, kind)
	}
}

func (f *fields) object(value any, name string) *Object {
	object, ok := value.(*Object)
	if !ok {
		f.fail(name, "an object")
	}
	return object
}

func (f *fields) list(value any, name string) []any {
	list, ok := value.([]any)
	if !ok {
		f.fail(name, "a list")
	}
	return list
}

func (f *fields) text(value any, name string) string {
	s, ok := value.(string)
	if !ok {
		f.fail(name, "a string")
	}
	return s
}

func (f *fields) number(value any, name string) float64 {
	n, ok := value.(float64)
	if !ok {
		f.fail(name, "a number")
	}
	return n
}

func (f *fields) texts(value any, name string) []string {
	list := f.list(value, name)
	out := make([]string, len(list))
	for i, item := range list {
		out[i] = f.text(item, fmt.Sprintf("%s[%d]", name, i))
	}
	return out
}
