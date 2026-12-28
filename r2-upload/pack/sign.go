package pack

import (
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"

	"github.com/bogusyogi/rightkit/r2-upload/sign"
)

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
				about, err := sign.ReadPlist(plist)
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
		if entry.Type().IsRegular() && sign.IsMachO(path) {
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

// signApp signs everything in the app and then reads back what customers will get.
func signApp(s sign.Signer, app string, mac *Mac) error {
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
		if err = errors.Join(err, s.Sign(filepath.Join(app, p), args...)); err != nil {
			return err
		}
	}
	if _, err := sign.Run(sign.Quick, "/usr/bin/codesign", "--verify", "--deep", "--strict", "--all-architectures", app); err != nil {
		return err
	}
	for _, p := range programs {
		if err := s.Check(filepath.Join(app, p), mac.Entitlements[p], mac.Identifiers[p], true); err != nil {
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
		has, err := sign.EntitlementsOf(filepath.Join(app, p))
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

type info struct{ Name, Version, Program string }

func readInfo(app string) (info, error) {
	plist, err := sign.ReadPlist(filepath.Join(app, "Contents", "Info.plist"))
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
