package ownerpath

import (
	"path/filepath"
	"runtime"
	"testing"
)

func TestOnlyOnePlainSpellingOfAnOwnerPathIsTaken(t *testing.T) {
	good, bad := "/Users/Sam/Data", []string{"", "/", "Data", "/Users/Sam/../Data", "/Users/Sam/Data/"}
	if runtime.GOOS == "windows" {
		good, bad = `C:\Users\Sam\Data`, []string{"", `C:\`, `C:Data`, `\Users\Sam`, `\\server\share\Data`, `\\?\C:\Users\Sam`,
			`C:\Users\SAM~1\Data`, `C:\Users\Sam\Data.`, `C:\Users\Sam \Data`, `C:\Users\Sam\Data:stream`, `C:/Users/Sam`}
	}
	if got, err := Plain(good); err != nil || got != Fold(good) {
		t.Errorf("%q: %q, %v", good, got, err)
	}
	for _, path := range bad {
		if _, err := Plain(path); err == nil {
			t.Errorf("%q was accepted", path)
		}
	}
}

func TestOverlapIsByWholeFolderNamesInEitherDirection(t *testing.T) {
	root := filepath.Join(filepath.VolumeName(t.TempDir())+string(filepath.Separator), "data")
	owner := []string{Fold(filepath.Join(root, "App"))}
	for path, want := range map[string]bool{
		filepath.Join(root, "App"):           true,
		filepath.Join(root, "App", "run"):    true,
		root:                                 true,
		filepath.Join(root, "App-run"):       false,
		filepath.Join(root, "Other"):         false,
		filepath.Join(root, "APP", "nested"): runtime.GOOS != "linux",
	} {
		if Overlaps(Fold(path), owner) != want {
			t.Errorf("%q: not %v", path, want)
		}
	}
	if runtime.GOOS == "darwin" && (Fold("/private/var/X") != Fold("/var/x") || Fold("/System/Volumes/Data/Users/a") != "/users/a") {
		t.Error("the Mac's second spelling of a system folder is another folder")
	}
}
