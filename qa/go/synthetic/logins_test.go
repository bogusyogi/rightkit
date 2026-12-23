package synthetic

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestTheSetHoldsTenThousandDistinctLoginsWithReservedAddresses(t *testing.T) {
	const count = 10_000
	logins := Logins(count, FreshSeed())
	if len(logins) != count {
		t.Fatal("the synthetic set size")
	}
	titles, passwords := map[string]bool{}, map[string]bool{}
	for _, login := range logins {
		titles[login.Title], passwords[login.Password] = true, true
		if !strings.HasSuffix(login.URL, ".invalid") || !strings.HasPrefix(login.Username, "tester-") {
			t.Fatal("an address outside the reserved .invalid domain:", login.Title)
		}
	}
	if len(titles) != count || len(passwords) != count {
		t.Fatal("titles and passwords are not all distinct")
	}
	one := logins[0]
	if strings.Contains(fmt.Sprintf("%v %+v %#v %s", one, one, one, one), one.Password) {
		t.Fatal("a login printed its password")
	}
}

func TestTheCSVHasTheExportColumnsAndIsRemovedOnce(t *testing.T) {
	path := filepath.Join(t.TempDir(), "logins.csv")
	login := Login{Title: `a, "b"`, Username: "u", URL: "https://x.invalid", Password: "p"}
	if err := WriteChromeCSV(path, []Login{login}); err != nil {
		t.Fatal(err)
	}
	got, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	if string(got) != "name,url,username,password,note\n\"a, \"\"b\"\"\",https://x.invalid,u,p,\n" {
		t.Fatalf("got %q", got)
	}
	if err := RemoveIfPresent(path); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(path); err == nil {
		t.Fatal("the file is still there")
	}
	if err := RemoveIfPresent(path); err != nil {
		t.Fatal(err)
	}
}
