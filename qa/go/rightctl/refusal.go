package rightctl

import (
	"encoding/json"
	"errors"
	"fmt"
	"strings"
)

// Token is what a refused order carries in place of the session's token.
type Token string

const (
	WrongToken Token = "wrong"
	NoToken    Token = "none"
)

// What the door says for each. Its caller check refuses with the same code, so the code alone proves
// nothing about the token.
var refusalReason = map[Token]string{
	WrongToken: "is not this run's token",
	NoToken:    "the order carries none",
}

// Refused sends one health order with a wrong token or with none and returns the code the app's door
// refused it with. An order that is answered, or refused for another reason, fails the test.
func (s *Session) Refused(token Token) string {
	s.t.Helper()
	answer, err := qa(s.config, "probe", []string{"--auth", string(token)}, nil)
	if err != nil {
		s.t.Fatal(err)
	}
	code, err := refusalCode(answer, token)
	if err != nil {
		s.t.Fatal(err)
	}
	return code
}

func refusalCode(answer []byte, token Token) (string, error) {
	var said struct {
		Refused bool   `json:"refused"`
		Code    string `json:"code"`
		Message string `json:"message"`
	}
	if err := json.Unmarshal(answer, &said); err != nil {
		return "", fmt.Errorf("probe with %s token: its answer has another form", token)
	}
	if !said.Refused {
		return "", fmt.Errorf("probe with %s token: the order was answered", token)
	}
	reason, known := refusalReason[token]
	if !known {
		return "", errors.New("probe takes WrongToken or NoToken")
	}
	if said.Code == "" || !strings.Contains(said.Message, reason) {
		return "", fmt.Errorf("probe with %s token: refused for another reason: %s: %s", token, said.Code, said.Message)
	}
	return said.Code, nil
}
