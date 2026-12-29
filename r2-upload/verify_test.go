package r2upload

import "testing"

// A folder that only says it was signed gets no further: no token is read and nothing is asked of GitHub.
func TestAReleaseIsNotTakenAtItsWord(t *testing.T) {
	s := NewService()
	s.Token = func(name string) (string, error) { t.Errorf("read the %s token", name); return "", nil }
	s.GH = func(args ...string) ([]byte, error) { t.Errorf("ran gh %v", args); return nil, nil }
	for _, apply := range []bool{false, true} {
		_, err := s.Publish(plan(t, "1.0.0", Patch), apply)
		refused(t, err, "is not signed")
	}
}
