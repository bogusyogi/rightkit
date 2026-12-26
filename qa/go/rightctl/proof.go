package rightctl

// Proof says that something was seen to be true of one run of the app, such as that outside changes are refused. A
// journey's own type keeps it and checks it before it acts. Restart and Close end it; the zero Proof holds for nothing.
type Proof struct {
	s   *Session
	run int
}

// Prove records a proof for the run of the app that is going now. Call it only after seeing what it proves.
func (s *Session) Prove() Proof { return Proof{s, s.run} }

// Holds reports whether the proof was made on s, for the run of the app that is still going.
func (p Proof) Holds(s *Session) bool { return p.s != nil && p.s == s && p.run == s.run }

// Revoke ends every Proof of the current run of the app: for a caller that sees the account is no longer safe.
func (s *Session) Revoke() { s.run++ }
