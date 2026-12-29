package owner

import "testing"

func TestInstalledRootsCannotBeEnabledByStage(t *testing.T) {
	t.Setenv("RIGHT_RELEASE_QA_STAGE", "installed")
	for _, tc := range []struct {
		os         osKind
		root, file string
	}{
		{osMac, "/Applications", "/Applications/Demo.app"},
		{osWindows, "C:\\Program Files", "C:\\Program Files\\Demo\\Demo.exe"},
	} {
		if decideInstalled(tc.os, "app", tc.file, []string{tc.root}) == nil {
			t.Errorf("accepted installed %s", tc.file)
		}
		if err := decideInstalled(tc.os, "app", tc.root+"-scratch/demo-dev", []string{tc.root}); err != nil {
			t.Error(err)
		}
	}
}
