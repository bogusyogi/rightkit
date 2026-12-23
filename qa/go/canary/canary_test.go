package canary

import (
	"encoding/binary"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"unicode/utf16"

	"github.com/bogusyogi/rightkit/qa/go/owner"
)

func TestCanariesDifferAreFoundAsUTF8AndUTF16LEAndNeverPrint(t *testing.T) {
	one, two := New("qa", "one"), New("qa", "one")
	if !strings.HasPrefix(one.Text(), "qa-one-") || one.Text() == two.Text() {
		t.Fatal("canaries are not distinct")
	}
	var wide []byte
	for _, u := range utf16.Encode([]rune(one.Text())) {
		wide = binary.LittleEndian.AppendUint16(wide, u)
	}
	if !one.FoundIn([]byte("x"+one.Text()+"y")) || !one.FoundIn(wide) || two.FoundIn(wide) {
		t.Fatal("the search is wrong")
	}
	printed := fmt.Sprint(one, *one, []*Canary{one}) + fmt.Sprintf("%v %+v %#v %s %q %x %d", one, *one, one, one, *one, one, *one)
	if strings.Contains(printed, one.Text()) || strings.Contains(printed, fmt.Sprintf("%x", one.Text())) {
		t.Fatal("a canary printed its value")
	}
}

func TestASurfacePassesOnlyWhenItWasSearchedAndIsClean(t *testing.T) {
	dir := t.TempDir()
	c := New("qa", "file")
	one := []*Canary{c}
	if err := ScanSurface("folder", dir, one); err == nil || !strings.Contains(err.Error(), "holds no files") {
		t.Fatal("an empty surface:", err)
	}
	write(t, filepath.Join(dir, "clean.log"), "nothing here")
	if err := ScanSurface("folder", dir, one); err != nil {
		t.Fatal(err)
	}
	write(t, filepath.Join(dir, "leak.log"), c.Text())
	err := ScanSurface("folder", dir, one)
	if err == nil || !strings.Contains(err.Error(), "leak.log") || strings.Contains(err.Error(), c.Text()) {
		t.Fatal("a leak was not reported by its path alone")
	}
	if ScanSurface("folder", filepath.Join(dir, "absent"), one) == nil {
		t.Fatal("a missing surface passed")
	}
}

func TestAnUnfollowedLinkFailsTheSurface(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("creating a symbolic link needs a privilege on Windows")
	}
	dir := t.TempDir()
	write(t, filepath.Join(dir, "clean.log"), "nothing here")
	if err := os.Symlink(filepath.Join(dir, "clean.log"), filepath.Join(dir, "link")); err != nil {
		t.Fatal(err)
	}
	err := ScanSurface("folder", dir, []*Canary{New("qa", "link")})
	if err == nil || !strings.Contains(err.Error(), "symbolic links") {
		t.Fatal(err)
	}
}

func TestAnIncompleteOrTruncatedWindowReadIsRefused(t *testing.T) {
	if _, err := elementValues(owner.DomReply{Count: 2, Matches: []owner.DomMatch{{}}}); err == nil {
		t.Fatal("an incomplete read passed")
	}
	if _, err := elementValues(owner.DomReply{Count: 1, Matches: []owner.DomMatch{{Truncated: true}}}); err == nil {
		t.Fatal("a truncated read passed")
	}
}

func write(t *testing.T, path, text string) {
	t.Helper()
	if err := os.WriteFile(path, []byte(text), 0o600); err != nil {
		t.Fatal(err)
	}
}
