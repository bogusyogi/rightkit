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

// texts calls see with every text in value, the names of its fields included.
func texts(value any, see func(string)) {
	switch v := value.(type) {
	case string:
		see(v)
	case []any:
		for _, item := range v {
			texts(item, see)
		}
	case map[string]any:
		for name, item := range v {
			see(name)
			texts(item, see)
		}
	}
}

// refuseNever is an error when an order or a command names something of Config.Never. It is asked before anything is sent.
func (c Config) refuseNever(order any) error {
	if len(c.Never) == 0 {
		return nil
	}
	sent, err := json.Marshal(order)
	if err != nil {
		return fmt.Errorf("read an order before sending it: %w", err)
	}
	var read any
	if err := json.Unmarshal(sent, &read); err != nil {
		return fmt.Errorf("read an order before sending it: %w", err)
	}
	var said []string
	texts(read, func(text string) { said = append(said, plain(text)) })
	for _, never := range c.Never {
		name := plain(never)
		if name == "" {
			return fmt.Errorf("Config.Never holds a text without letters or digits")
		}
		for _, text := range said {
			if strings.Contains(text, name) {
				return fmt.Errorf("not sent: a journey may never use %q", never)
			}
		}
	}
	return nil
}
