package pack

import (
	"bytes"
	"context"
	"crypto/sha256"
	"debug/macho"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
	"time"
)

const (
	developerID = "Developer ID Application: Adrian D'souza (6KLGD3LLKF)"
	team        = "6KLGD3LLKF"
	quick       = 5 * time.Minute
)

// run gives what a command printed. A command that waits for something nobody will answer is stopped, not waited for.
func run(limit time.Duration, name string, args ...string) (string, error) {
	return runIn("", limit, name, args...)
}

func runIn(folder string, limit time.Duration, name string, args ...string) (string, error) {
	ctx, cancel := context.WithTimeout(context.Background(), limit)
	defer cancel()
	command := exec.CommandContext(ctx, name, args...)
	command.Dir = folder
	command.Env = append(os.Environ(), "COPYFILE_DISABLE=1")
	command.WaitDelay = 5 * time.Second
	var out, problem bytes.Buffer
	command.Stdout, command.Stderr = &out, &problem
	err := command.Run()
	if ctx.Err() != nil {
		err = fmt.Errorf("gave no answer in %s", limit)
	}
	if err != nil {
		return out.String(), fmt.Errorf("%s %s: %w: %s", filepath.Base(name), args[0], err, strings.TrimSpace(problem.String()+out.String()))
	}
	return out.String(), nil
}

// signer signs with one identity. Tests use "-", which signs without a certificate and so without Apple's timestamp.
type signer struct{ identity string }

func (s signer) real() bool { return s.identity != "-" }

func (s signer) sign(path string, args ...string) error {
	if s.real() {
		args = append(args, "--timestamp")
	}
	_, err := run(quick, "/usr/bin/codesign", append(append([]string{"--force", "--sign", s.identity}, args...), path)...)
	return err
}

// try signs a throwaway program, so a missing certificate or a locked keychain is known before any work is done.
func (s signer) try(scratch string) error {
	trial := filepath.Join(scratch, "trial")
	if _, err := run(quick, "/bin/cp", "/usr/bin/true", trial); err != nil {
		return err
	}
	defer os.Remove(trial)
	if err := s.sign(trial); err != nil {
		return fmt.Errorf("this Mac cannot sign (over SSH the keychain is locked; a CI job must first add the certificate): %w", err)
	}
	return nil
}

// programsIn lists what has to be signed, by path inside the app with "/", innermost first: a signature covers everything
// inside it. "." is the app itself.
// The main program of a bundle is signed with its bundle, never alone.
func programsIn(app string) ([]string, error) {
	var found []string
	mains := map[string]bool{}
	err := filepath.WalkDir(app, func(path string, entry fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		inside, err := filepath.Rel(app, path)
		if err != nil {
			return err
		}
		if entry.IsDir() {
			plist := filepath.Join(path, "Contents", "Info.plist")
			_, missing := os.Stat(plist)
			switch extension := filepath.Ext(path); {
			case extension == ".framework":
				found = append(found, inside)
			case slices.Contains([]string{".app", ".appex", ".xpc", ".bundle", ".plugin"}, extension) && missing == nil:
				about, err := readPlist(plist)
				if err != nil {
					return err
				}
				// A bundle that only holds files names no program; it is signed all the same.
				if name, _ := about["CFBundleExecutable"].(string); name != "" {
					mains[filepath.Join(inside, "Contents", "MacOS", name)] = true
				}
				found = append(found, inside)
			}
			return nil
		}
		if entry.Type().IsRegular() && isMachO(path) {
			found = append(found, inside)
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	found = slices.DeleteFunc(found, func(path string) bool { return mains[path] })
	depth := func(path string) int {
		if path == "." {
			return -1
		}
		return strings.Count(path, "/")
	}
	slices.SortFunc(found, func(a, b string) int {
		if by := depth(b) - depth(a); by != 0 {
			return by
		}
		return strings.Compare(a, b)
	})
	return found, nil
}

func isMachO(path string) bool {
	if fat, err := macho.OpenFat(path); err == nil {
		fat.Close()
		return true
	}
	thin, err := macho.Open(path)
	if err == nil {
		thin.Close()
	}
	return err == nil
}

// signApp signs everything in the app and then reads back what customers will get.
func (s signer) signApp(app string, mac *Mac) error {
	programs, err := programsIn(app)
	if err != nil {
		return err
	}
	if err := checkSigningSettings(app, mac, programs); err != nil {
		return err
	}
	for _, p := range programs {
		if p == "." { // last, and its signature covers the lists
			err = hashLists(app, mac.HashLists, true)
		}
		args := []string{"--options", "runtime"}
		if plist := mac.Entitlements[p]; plist != "" {
			args = append(args, "--entitlements", plist)
		}
		if name := mac.Identifiers[p]; name != "" {
			args = append(args, "--identifier", name)
		}
		if err = errors.Join(err, s.sign(filepath.Join(app, p), args...)); err != nil {
			return err
		}
	}
	if _, err := run(quick, "/usr/bin/codesign", "--verify", "--deep", "--strict", "--all-architectures", app); err != nil {
		return err
	}
	for _, p := range programs {
		if err := s.check(filepath.Join(app, p), mac.Entitlements[p], mac.Identifiers[p], true); err != nil {
			return fmt.Errorf("%s: %w", p, err)
		}
	}
	return nil
}

// checkSigningSettings refuses a setting for a program that is not there, and a program that would lose what it now may do.
func checkSigningSettings(app string, mac *Mac, programs []string) error {
	for what, setting := range map[string]map[string]string{"entitlements": mac.Entitlements, "identifiers": mac.Identifiers} {
		for path := range setting {
			if !slices.Contains(programs, path) {
				return fmt.Errorf("mac.%s names %q, which is not a program or bundle in the app", what, path)
			}
		}
	}
	for _, p := range programs {
		if mac.Entitlements[p] != "" {
			continue
		}
		has, err := entitlementsOf(filepath.Join(app, p))
		if err != nil {
			return err
		}
		if len(has) > 0 {
			return fmt.Errorf("%s was built with entitlements, and mac.entitlements does not name it: it would lose them", p)
		}
	}
	return hashLists(app, mac.HashLists, false)
}

// hashLists refuses a file that is not what its list says or, once signing has changed the libraries, writes what they are now.
func hashLists(app string, lists []string, write bool) error {
	for _, path := range lists {
		var list map[string]any
		text, err := os.ReadFile(filepath.Join(app, path))
		err = errors.Join(err, json.Unmarshal(text, &list))
		files, _ := list["files"].([]any)
		for _, one := range files {
			file, _ := one.(map[string]any)
			name, _ := file["path"].(string)
			content, problem := os.ReadFile(filepath.Join(app, filepath.Dir(path), name))
			sum := fmt.Sprintf("%x", sha256.Sum256(content))
			if problem != nil || !filepath.IsLocal(name) || !write && file["sha256"] != sum {
				return fmt.Errorf("mac.hashLists: %q is not the file that %s lists", name, path)
			}
			file["sha256"], file["bytes"] = sum, len(content)
		}
		if write && err == nil {
			text, _ = json.MarshalIndent(list, "", "  ")
			err = os.WriteFile(filepath.Join(app, path), text, 0o644)
		}
		if err != nil || len(files) == 0 {
			return fmt.Errorf("mac.hashLists: %s lists no files: %v", path, err)
		}
	}
	return nil
}

// check reads a signature back from the file itself.
func (s signer) check(path, plist, identifier string, runtime bool) error {
	_, about, err := describe(path)
	if err != nil {
		return err
	}
	if s.real() {
		for _, want := range []string{"\nAuthority=" + developerID + "\n", "\nTeamIdentifier=" + team + "\n", "\nTimestamp="} {
			if !strings.Contains(about, want) {
				return fmt.Errorf("its signature has no %s", strings.TrimSpace(want))
			}
		}
	}
	if runtime && !strings.Contains(about, "runtime)") {
		return errors.New("is signed without the hardened runtime, which Apple requires")
	}
	if identifier != "" && !strings.Contains(about, "\nIdentifier="+identifier+"\n") {
		return fmt.Errorf("is not signed as %s", identifier)
	}
	if plist == "" {
		return nil
	}
	want, err := readPlist(plist)
	if err != nil {
		return err
	}
	has, err := entitlementsOf(path)
	if err == nil && !reflect.DeepEqual(has, want) {
		err = fmt.Errorf("does not have the entitlements in %s", plist)
	}
	return err
}

// describe gives codesign's text about a file. Something never signed is not an error.
func describe(path string) (signed bool, about string, err error) {
	command := exec.Command("/usr/bin/codesign", "-dvv", path)
	out, err := command.CombinedOutput()
	if err != nil && strings.Contains(string(out), "not signed at all") {
		return false, "", nil
	}
	if err != nil {
		return false, "", fmt.Errorf("codesign -dvv: %w: %s", err, strings.TrimSpace(string(out)))
	}
	return true, "\n" + string(out), nil
}

func entitlementsOf(path string) (map[string]any, error) {
	signed, _, err := describe(path)
	if err != nil || !signed {
		return nil, err
	}
	text, err := run(quick, "/usr/bin/codesign", "-d", "--entitlements", "-", "--xml", path)
	if err != nil || strings.TrimSpace(strings.Trim(text, "\x00")) == "" {
		return nil, err
	}
	file, err := os.CreateTemp("", "right-package-")
	if err != nil {
		return nil, err
	}
	defer os.Remove(file.Name())
	_, err = file.WriteString(strings.Trim(text, "\x00"))
	if err = errors.Join(err, file.Close()); err != nil {
		return nil, err
	}
	return readPlist(file.Name())
}

func readPlist(path string) (map[string]any, error) {
	text, err := run(quick, "/usr/bin/plutil", "-convert", "json", "-o", "-", path)
	if err != nil {
		return nil, err
	}
	var out map[string]any
	err = json.Unmarshal([]byte(text), &out)
	return out, err
}

type info struct{ Name, Version, Program string }

func readInfo(app string) (info, error) {
	plist, err := readPlist(filepath.Join(app, "Contents", "Info.plist"))
	if err != nil {
		return info{}, err
	}
	text := func(key string) string { value, _ := plist[key].(string); return value }
	about := info{strings.TrimSuffix(filepath.Base(app), ".app"), text("CFBundleShortVersionString"), text("CFBundleExecutable")}
	if about.Program == "" || strings.ContainsRune(about.Program, '/') {
		return info{}, fmt.Errorf("%s names no main program", filepath.Base(app))
	}
	return about, nil
}
