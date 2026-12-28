package main

import (
	"crypto/sha256"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

const program = "#!/bin/sh\ncase \"$1\" in\n  --version) echo \"demo 1.2.3\" ;;\n  completion) echo \"completion $2\" ;;\nesac\n"

func must(t *testing.T, err error) {
	t.Helper()
	if err != nil {
		t.Fatal(err)
	}
}

func write(t *testing.T, path, text string, mode os.FileMode) string {
	t.Helper()
	must(t, os.MkdirAll(filepath.Dir(path), 0o755))
	must(t, os.WriteFile(path, []byte(text), mode))
	return path
}

func link(t *testing.T, to, at string) {
	t.Helper()
	must(t, os.MkdirAll(filepath.Dir(at), 0o755))
	must(t, os.Symlink(to, at))
}

func there(path string) bool { _, err := os.Lstat(path); return err == nil }

func empty(t *testing.T, folder string) {
	t.Helper()
	inside, err := os.ReadDir(folder)
	must(t, err)
	if len(inside) > 0 {
		t.Errorf("%s was written to", folder)
	}
}

func onLinux(t *testing.T) {
	if runtime.GOOS != "linux" {
		t.Skip("the installer is a Linux shell script")
	}
}

// unpacked is what a user has after opening the package.
func unpacked(t *testing.T) string {
	dir := t.TempDir()
	write(t, filepath.Join(dir, "bin", "demo"), program, 0o755)
	script, err := render(installScript, &Settings{Name: "demo", Title: "Demo", Completions: true})
	must(t, err)
	return write(t, filepath.Join(dir, "install.sh"), string(script), 0o755)
}

type result struct {
	ok           bool
	out, problem string
}

// sh runs the installer. It asks "id -u" who is installing; a stand-in on PATH answers, so both rules run under any account.
func sh(t *testing.T, script string, uid int, args ...string) result {
	t.Helper()
	fake := t.TempDir()
	write(t, filepath.Join(fake, "id"), fmt.Sprintf("#!/bin/sh\necho %d\n", uid), 0o755)
	command := exec.Command("sh", append([]string{script}, args...)...)
	command.Env = append(os.Environ(), "PATH="+fake+":"+os.Getenv("PATH"))
	var out, problem strings.Builder
	command.Stdout, command.Stderr = &out, &problem
	err := command.Run()
	return result{err == nil, out.String(), problem.String()}
}

func (r result) worked(t *testing.T) {
	t.Helper()
	if !r.ok {
		t.Fatalf("it failed: %s", r.problem)
	}
}

func (r result) refused(t *testing.T, because string) {
	t.Helper()
	if r.ok || !strings.Contains(r.problem, because) {
		t.Fatalf("worked %v, said %q, not %q", r.ok, r.problem, because)
	}
}

func installed(t *testing.T) (prefix, script, manifest string) {
	prefix, script = filepath.Join(t.TempDir(), "prefix"), unpacked(t)
	sh(t, script, 1000, "--prefix", prefix).worked(t)
	return prefix, script, filepath.Join(prefix, "share", "demo", "install-manifest")
}

func TestSettingsArePlain(t *testing.T) {
	for _, text := range []string{`{"name":"../x","license":"L"}`, `{"name":"demo","license":"L","title":"a\nb"}`, `{"name":"demo","license":"L","extra":1}`, `{"name":"demo"}`} {
		if _, err := read(write(t, filepath.Join(t.TempDir(), "installer.json"), text, 0o644)); err == nil {
			t.Errorf("%s was accepted", text)
		}
	}
	script, err := render(installScript, &Settings{Name: "demo", Title: "it's $(here)"})
	must(t, err)
	if !strings.Contains(string(script), `TITLE='it'\''s $(here)'`) || strings.Contains(string(script), "complete_for") {
		t.Error("the title is not quoted, or the completions are there unasked")
	}
}

func TestUninstallRemovesExactlyWhatWasInstalled(t *testing.T) {
	onLinux(t)
	prefix, script, manifest := installed(t)
	content, err := os.ReadFile(manifest)
	must(t, err)
	listed := strings.Fields(string(content))
	if len(listed) != 4 {
		t.Fatalf("the manifest lists %v", listed)
	}
	mine := write(t, filepath.Join(prefix, "bin", "other"), "mine", 0o644)
	sh(t, script, 1000, "--uninstall", "--prefix", prefix).worked(t)
	for _, file := range append(listed, manifest) {
		if there(file) {
			t.Errorf("%s is still there", file)
		}
	}
	if !there(mine) {
		t.Error("a file of the user is gone")
	}
}

func TestUninstallKeepsWhatIsOutsideThePrefix(t *testing.T) {
	onLinux(t)
	prefix, script, manifest := installed(t)
	outside := write(t, filepath.Join(t.TempDir(), "keep"), "mine", 0o644)
	sibling := write(t, filepath.Join(prefix, "..", "beside"), "mine", 0o644)
	entries := fmt.Sprintf("%s\n%s/../beside\n%s/bin/demo\n", outside, prefix, prefix)
	write(t, manifest, entries, 0o644)
	r := sh(t, script, 1000, "--uninstall", "--prefix", prefix)
	r.refused(t, "not fully removed")
	content, err := os.ReadFile(manifest)
	must(t, err)
	if !there(outside) || !there(sibling) || there(filepath.Join(prefix, "bin", "demo")) || string(content) != entries ||
		!strings.Contains(r.out, "skipping "+outside) || !strings.Contains(r.out, "skipping "+prefix+"/../beside") || strings.Contains(r.out, "removed from") {
		t.Errorf("it said %q", r.out)
	}
}

func TestUninstallRemovesALinkAndNotItsTarget(t *testing.T) {
	onLinux(t)
	prefix, script, manifest := installed(t)
	target, at := write(t, filepath.Join(t.TempDir(), "target"), "mine", 0o644), filepath.Join(prefix, "bin", "link")
	link(t, target, at)
	write(t, manifest, at+"\n", 0o644)
	sh(t, script, 1000, "--uninstall", "--prefix", prefix).worked(t)
	if there(at) || !there(target) {
		t.Error("the link is still there, or its target is gone")
	}
}

func TestUpgradeDoesNotWriteThroughLinks(t *testing.T) {
	onLinux(t)
	prefix, script, manifest := installed(t)
	completion := filepath.Join(prefix, "share", "zsh", "site-functions", "_demo")
	target := write(t, filepath.Join(t.TempDir(), "rc"), "mine", 0o644)
	must(t, os.Remove(completion))
	link(t, target, completion)
	stale, outside := write(t, filepath.Join(prefix, "bin", "old"), "old", 0o644), write(t, filepath.Join(t.TempDir(), "keep"), "mine", 0o644)
	write(t, manifest, stale+"\n"+outside+"\n", 0o644)
	sh(t, script, 1000, "--prefix", prefix).worked(t)
	content, err := os.ReadFile(target)
	must(t, err)
	about, err := os.Lstat(completion)
	must(t, err)
	if string(content) != "mine" || !about.Mode().IsRegular() || there(stale) || !there(outside) {
		t.Error("it wrote through the link, kept the stale file or removed one outside")
	}
}

func TestADestinationThatIsALinkToAFolderIsReplaced(t *testing.T) {
	onLinux(t)
	prefix, script, manifest := installed(t)
	outside := t.TempDir()
	destinations := []string{filepath.Join(prefix, "share", "zsh", "site-functions", "_demo"), filepath.Join(prefix, "bin", "demo"), manifest}
	for _, destination := range destinations {
		must(t, os.Remove(destination))
		link(t, outside, destination)
	}
	sh(t, script, 1000, "--prefix", prefix).worked(t)
	empty(t, outside)
	for _, destination := range destinations {
		if about, err := os.Lstat(destination); err != nil || !about.Mode().IsRegular() {
			t.Errorf("%s is not a file", destination)
		}
	}
}

func TestRootFollowsNoFolderLinkOutOfThePrefix(t *testing.T) {
	onLinux(t)
	t.Run("listed files survive", func(t *testing.T) {
		prefix, script, manifest := installed(t)
		outside := t.TempDir()
		kept := write(t, filepath.Join(outside, "keep"), "mine", 0o644)
		link(t, outside, filepath.Join(prefix, "lib"))
		write(t, manifest, prefix+"/lib/keep\n", 0o644)
		sh(t, script, 0, "--prefix", prefix).worked(t)
		if !there(kept) {
			t.Fatal("the upgrade removed it")
		}
		write(t, manifest, prefix+"/lib/keep\n", 0o644)
		r := sh(t, script, 0, "--uninstall", "--system", "--prefix", prefix)
		if r.ok || !strings.Contains(r.out, "skipping") || !there(kept) || !there(manifest) {
			t.Errorf("the uninstall worked %v and said %q", r.ok, r.out)
		}
	})
	for _, args := range [][]string{nil, {"--system"}} {
		t.Run("install refuses "+strings.Join(args, ""), func(t *testing.T) {
			prefix, outside := filepath.Join(t.TempDir(), "prefix"), t.TempDir()
			link(t, outside, filepath.Join(prefix, "share", "zsh"))
			sh(t, unpacked(t), 0, append(args, "--prefix", prefix)...).refused(t, "leads outside")
			empty(t, outside)
			if there(filepath.Join(prefix, "bin")) {
				t.Error("it wrote before it refused")
			}
		})
	}
	t.Run("uninstall refuses a moved manifest", func(t *testing.T) {
		prefix, script, manifest := installed(t)
		moved := filepath.Join(t.TempDir(), "moved")
		must(t, os.Rename(filepath.Dir(manifest), moved))
		link(t, moved, filepath.Dir(manifest))
		sh(t, script, 0, "--uninstall", "--prefix", prefix).refused(t, "leads outside")
		if !there(filepath.Join(moved, "install-manifest")) || !there(filepath.Join(prefix, "bin", "demo")) {
			t.Error("it removed something")
		}
	})
}

func TestAUserMayLinkFoldersTheyOwn(t *testing.T) {
	onLinux(t)
	prefix, elsewhere, script := filepath.Join(t.TempDir(), "prefix"), t.TempDir(), unpacked(t)
	link(t, elsewhere, filepath.Join(prefix, "share"))
	for range 2 {
		sh(t, script, 1000, "--prefix", prefix).worked(t)
	}
	if !there(filepath.Join(elsewhere, "demo", "install-manifest")) {
		t.Fatal("it did not follow the link")
	}
	sh(t, script, 1000, "--uninstall", "--prefix", prefix).worked(t)
	if there(filepath.Join(elsewhere, "zsh", "site-functions", "_demo")) || there(filepath.Join(elsewhere, "demo")) {
		t.Error("the uninstall left files behind the link")
	}
}

func TestAUserMayNotUseSomeoneElsesFolder(t *testing.T) {
	onLinux(t)
	theirs := "/usr/share" // root's, for everyone but root
	if os.Getuid() == 0 {
		theirs = t.TempDir()
		must(t, os.Chown(theirs, 4242, 4242))
	}
	prefix := filepath.Join(t.TempDir(), "prefix")
	link(t, theirs, filepath.Join(prefix, "share", "zsh"))
	sh(t, unpacked(t), 1000, "--prefix", prefix).refused(t, "leads outside")
	if there(filepath.Join(prefix, "bin")) {
		t.Error("it wrote before it refused")
	}
}

func TestAPrefixMayBeALink(t *testing.T) {
	onLinux(t)
	script := unpacked(t)
	for _, uid := range []int{1000, 0} {
		real, prefix := t.TempDir(), filepath.Join(t.TempDir(), "link")
		link(t, real, prefix)
		sh(t, script, uid, "--prefix", prefix).worked(t)
		if !there(filepath.Join(real, "bin", "demo")) {
			t.Fatal("nothing was installed")
		}
		sh(t, script, uid, "--uninstall", "--prefix", prefix).worked(t)
		if there(filepath.Join(real, "bin", "demo")) {
			t.Error("the uninstall left the program")
		}
	}
}

func TestAWrongChecksumStopsBeforeAnythingIsWritten(t *testing.T) {
	onLinux(t)
	tarball := write(t, filepath.Join(t.TempDir(), "demo-1.2.3-linux-x86_64.tar.gz"), "not the release", 0o644)
	prefix, script := filepath.Join(t.TempDir(), "prefix"), unpacked(t)
	write(t, tarball+".sha256", strings.Repeat("0", 64)+"  x\n", 0o644)
	sh(t, script, 1000, "--prefix", prefix, "--tarball", tarball).refused(t, "checksum mismatch")
	write(t, tarball+".sha256", "", 0o644)
	sh(t, script, 1000, "--prefix", prefix, "--tarball", tarball).refused(t, "no hash")
	sh(t, script, 1000, "--prefix", prefix, "--tarball", tarball, "--sha256", strings.Repeat("f", 64)).refused(t, "checksum mismatch")
	if there(prefix) {
		t.Error("something was written")
	}
}

func TestThePackageInstalls(t *testing.T) {
	onLinux(t)
	work := t.TempDir()
	settings := write(t, filepath.Join(work, "installer.json"), `{"name":"demo","title":"Demo","completions":true,"license":"LICENSE","out":"out"}`, 0o644)
	write(t, filepath.Join(work, "LICENSE"), "text", 0o644)
	made, err := pack(settings, write(t, filepath.Join(work, "demo"), program, 0o755), "")
	must(t, err)
	content, err := os.ReadFile(made)
	must(t, err)
	sum, err := os.ReadFile(made + ".sha256")
	must(t, err)
	if want := fmt.Sprintf("%x  %s\n", sha256.Sum256(content), filepath.Base(made)); string(sum) != want {
		t.Fatalf("the .sha256 is %q, not %q", sum, want)
	}
	opened := t.TempDir()
	must(t, exec.Command("tar", "-xzf", made, "-C", opened).Run())
	script := filepath.Join(opened, strings.TrimSuffix(filepath.Base(made), ".tar.gz"), "install.sh")
	for said, args := range map[string][]string{"Installed demo 1.2.3": nil, "Checksum OK": {"--tarball", made}} {
		prefix := filepath.Join(t.TempDir(), "prefix")
		r := sh(t, script, 1000, append(args, "--prefix", prefix)...)
		r.worked(t)
		if !strings.Contains(r.out, said) || !there(filepath.Join(prefix, "bin", "demo")) {
			t.Errorf("it said %q", r.out)
		}
	}
	if _, err := pack(settings, filepath.Join(work, "absent"), ""); err == nil {
		t.Error("a missing program was packed")
	}
}
