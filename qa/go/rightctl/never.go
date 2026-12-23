package rightctl

import (
	"encoding/json"
	"fmt"
	"strings"
	"unicode"
)

// plain is text in lower case with only its letters and digits, so that "rotate_history_key", "Rotate history key" and
// "rotate-history-key" are one.
func plain(text string) string {
	return strings.Map(func(r rune) rune {
		if unicode.IsLetter(r) || unicode.IsDigit(r) {
			return unicode.ToLower(r)
		}
		return -1
	}, text)
}

// refuseNever is an error when an order or a command names something of Config.Never. It is asked before anything is sent.
func (c Config) refuseNever(order any) error {
	sent, err := json.Marshal(order)
	if err != nil {
		return fmt.Errorf("read an order before sending it: %w", err)
	}
	whole := plain(string(sent))
	for _, never := range c.Never {
		name := plain(never)
		if name == "" {
			return fmt.Errorf("Config.Never holds a text without letters or digits")
		}
		if strings.Contains(whole, name) {
			return fmt.Errorf("not sent: a journey may never use %q", never)
		}
	}
	return nil
}
