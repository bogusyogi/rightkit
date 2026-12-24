package rightctl

// Looking without acting: the orders a caller that holds no Proof may send.

import "slices"

// Reads reports whether an order only looks.
func Reads(method string) bool {
	return slices.Contains([]string{"dom", "ax", "screenshot"}, method)
}

// Look sends an order that only looks, and refuses any other.
func (s *Session) Look(method string, params map[string]any, result any) {
	s.t.Helper()
	if !Reads(method) {
		s.t.Fatalf("%s is not a reading order", method)
		return
	}
	s.order(method, params, result)
}
