package store

// StopAt lets a test stop a restore at each of its steps.
func (s *Store) StopAt(step func(string)) { s.step = step }
