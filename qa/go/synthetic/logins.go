// Package synthetic makes the logins of import, speed and memory journeys. Every title, user name, address and password
// is made at run time from a seed. The addresses use the reserved .invalid domain, so no login can point at a real site.
package synthetic

import (
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"strings"
	"time"
)

const (
	passwordLen = 24
	alphabet    = "abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789"
)

// Login is one synthetic login. Formatting it shows its title only, never the password.
type Login struct {
	Title, Username, URL, Password string
}

// Format hides the password under every verb.
func (l Login) Format(f fmt.State, _ rune) {
	// Format has no way to answer an error; fmt keeps the writer's own.
	if _, err := io.WriteString(f, "<login "+l.Title+">"); err != nil {
		return
	}
}

// FreshSeed is a seed from the clock. Odd, so the generator state never starts at zero.
func FreshSeed() uint64 { return uint64(time.Now().UnixNano()) | 1 }

func next(state *uint64) uint64 {
	*state += 0x9E3779B97F4A7C15
	z := *state
	z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9
	z = (z ^ (z >> 27)) * 0x94D049BB133111EB
	return z ^ (z >> 31)
}

// Logins is count logins, numbered from zero, each with its own password drawn from seed.
func Logins(count int, seed uint64) []Login {
	state := seed
	logins := make([]Login, count)
	for n := range logins {
		password := make([]byte, passwordLen)
		for i := range password {
			password[i] = alphabet[next(&state)%uint64(len(alphabet))]
		}
		logins[n] = Login{
			Title:    fmt.Sprintf("Synthetic site %05d", n),
			Username: fmt.Sprintf("tester-%05d", n),
			URL:      fmt.Sprintf("https://site-%05d.invalid", n),
			Password: string(password),
		}
	}
	return logins
}

// csvField quotes a field when it holds a comma, a quote or a line break.
func csvField(value string) string {
	if strings.ContainsAny(value, ",\"\n\r") {
		return `"` + strings.ReplaceAll(value, `"`, `""`) + `"`
	}
	return value
}

// WriteChromeCSV writes the header and logins in the columns of a Chrome password export: name, url, username, password
// and an empty note. The file holds every password in plain text: remove it with RemoveIfPresent as soon as it was read,
// in a defer.
func WriteChromeCSV(path string, logins []Login) error {
	var text strings.Builder
	text.WriteString("name,url,username,password,note\n")
	for _, login := range logins {
		row := []string{csvField(login.Title), csvField(login.URL), csvField(login.Username), csvField(login.Password), ""}
		text.WriteString(strings.Join(row, ",") + "\n")
	}
	if err := os.WriteFile(path, []byte(text.String()), 0o600); err != nil {
		return fmt.Errorf("write the import file: %w", err)
	}
	return nil
}

// RemoveIfPresent deletes a fixture file. A file that is already gone is not an error; any other failure is.
func RemoveIfPresent(path string) error {
	if err := os.Remove(path); err != nil && !errors.Is(err, fs.ErrNotExist) {
		return fmt.Errorf("delete the import file: %w", err)
	}
	return nil
}
