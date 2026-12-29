// Package sign signs programs, asks Apple about them, and reads signatures back. right-package and right-direct both use it.
package sign

import (
	"bytes"
	"context"
	"debug/macho"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
	"time"
)

const (
	DeveloperID = "Developer ID Application: Adrian D'souza (6KLGD3LLKF)"
	Team        = "6KLGD3LLKF"
	Quick       = 5 * time.Minute
)

// Run gives what a command printed. A command that waits for something nobody will answer is stopped, not waited for.
func Run(limit time.Duration, name string, args ...string) (string, error) {
	return RunIn("", limit, name, args...)
}

func RunIn(folder string, limit time.Duration, name string, args ...string) (string, error) {
	return RunEnv(folder, os.Environ(), limit, name, args...)
}

// RunEnv is RunIn for a command that gets only env.
func RunEnv(folder string, env []string, limit time.Duration, name string, args ...string) (string, error) {
	ctx, cancel := context.WithTimeout(context.Background(), limit)
	defer cancel()
	command := exec.CommandContext(ctx, name, args...)
	command.Dir = folder
	command.Env = append(slices.Clone(env), "COPYFILE_DISABLE=1")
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

// Signer signs with one identity. Tests use "-", which signs without a certificate and so without Apple's timestamp.
type Signer struct{ Identity string }

func (s Signer) Real() bool { return s.Identity != "-" }

func (s Signer) Sign(path string, args ...string) error {
	if s.Real() {
		args = append(args, "--timestamp")
	}
	_, err := Run(Quick, "/usr/bin/codesign", append(append([]string{"--force", "--sign", s.Identity}, args...), path)...)
	return err
}

// Try signs a throwaway program, so a missing certificate or a locked keychain is known before any work is done.
func (s Signer) Try(scratch string) error {
	trial := filepath.Join(scratch, "trial")
	if _, err := Run(Quick, "/bin/cp", "/usr/bin/true", trial); err != nil {
		return err
	}
	defer os.Remove(trial)
	if err := s.Sign(trial); err != nil {
		return fmt.Errorf("this Mac cannot sign (over SSH the keychain is locked; a CI job must first add the certificate): %w", err)
	}
	return nil
}

func IsMachO(path string) bool {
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

// Check reads a signature back from the file itself.
func (s Signer) Check(path, plist, identifier string, runtime bool) error {
	_, about, err := Describe(path)
	if err != nil {
		return err
	}
	if s.Real() {
		for _, want := range []string{"\nAuthority=" + DeveloperID + "\n", "\nTeamIdentifier=" + Team + "\n", "\nTimestamp="} {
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
	want, err := ReadPlist(plist)
	if err != nil {
		return err
	}
	has, err := EntitlementsOf(path)
	if err == nil && !reflect.DeepEqual(has, want) {
		err = fmt.Errorf("does not have the entitlements in %s", plist)
	}
	return err
}

// Describe gives codesign's text about a file. Something never signed is not an error.
func Describe(path string) (signed bool, about string, err error) {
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

func EntitlementsOf(path string) (map[string]any, error) {
	signed, _, err := Describe(path)
	if err != nil || !signed {
		return nil, err
	}
	text, err := Run(Quick, "/usr/bin/codesign", "-d", "--entitlements", "-", "--xml", path)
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
	return ReadPlist(file.Name())
}

func ReadPlist(path string) (map[string]any, error) {
	text, err := Run(Quick, "/usr/bin/plutil", "-convert", "json", "-o", "-", path)
	if err != nil {
		return nil, err
	}
	var out map[string]any
	err = json.Unmarshal([]byte(text), &out)
	return out, err
}

// NotaryAccounts lists the ways to sign in to Apple's notary: this Mac's saved sign-in, then the three values a CI job sets.
// The saved one comes first because a terminal can carry old values that no longer work.
func NotaryAccounts() [][]string {
	accounts := [][]string{{"--keychain-profile", "apple-dev-notary"}}
	key, id, issuer := os.Getenv("APPLE_API_KEY_PATH"), os.Getenv("APPLE_API_KEY"), os.Getenv("APPLE_API_ISSUER")
	if key != "" && id != "" && issuer != "" {
		accounts = append(accounts, []string{"--key", key, "--key-id", id, "--issuer", issuer})
	}
	return accounts
}

func NotaryAccount() ([]string, error) {
	var problems error
	for _, account := range NotaryAccounts() {
		_, err := Run(Quick, "/usr/bin/xcrun", append([]string{"notarytool", "history", "--output-format", "json"}, account...)...)
		if err == nil {
			return account, nil
		}
		problems = errors.Join(problems, err)
	}
	return nil, fmt.Errorf("Apple's notary does not accept this machine's sign-in (a CI job sets APPLE_API_KEY_PATH, APPLE_API_KEY and APPLE_API_ISSUER): %w", problems)
}

// Notarize has Apple check a file and waits for the answer.
func Notarize(file string, account []string) error {
	text, err := Run(2*time.Hour, "/usr/bin/xcrun", append([]string{"notarytool", "submit", file, "--wait", "--output-format", "json"}, account...)...)
	var answer struct{ ID, Status string }
	if problem := json.Unmarshal([]byte(text), &answer); problem != nil || answer.ID == "" {
		return errors.Join(fmt.Errorf("Apple's notary gave no answer for %s", filepath.Base(file)), err)
	}
	if answer.Status != "Accepted" {
		reasons, _ := Run(Quick, "/usr/bin/xcrun", append([]string{"notarytool", "log", answer.ID}, account...)...)
		return fmt.Errorf("Apple refused %s (%s): %s", filepath.Base(file), answer.Status, reasons)
	}
	return nil
}

func MustBeFile(path string) error {
	info, err := os.Stat(path)
	if err == nil && !info.Mode().IsRegular() {
		err = fmt.Errorf("%s is not a file", path)
	}
	return err
}

// MacPrograms signs programs that are in no app, where they lie, and reads each signature back.
func MacPrograms(files []string) error {
	for _, file := range files {
		if !IsMachO(file) {
			return fmt.Errorf("%s is not a Mac program", file)
		}
		if err := (Signer{DeveloperID}).Sign(file, "--options", "runtime"); err != nil {
			return err
		}
		if err := CheckMacProgram(file); err != nil {
			return fmt.Errorf("%s: %w", file, err)
		}
	}
	return nil
}

// CheckMacProgram makes sure a program has our signature with Apple's timestamp and the hardened runtime, and was not changed since.
func CheckMacProgram(file string) error {
	if _, err := Run(Quick, "/usr/bin/codesign", "--verify", "--strict", "--all-architectures", file); err != nil {
		return err
	}
	return (Signer{DeveloperID}).Check(file, "", "", true)
}

// NotarizePrograms has Apple check signed programs, all in one request. Apple's answer cannot be put in a program that is in no app, so
// a Mac that opens it asks Apple.
func NotarizePrograms(files []string) error {
	folder, err := os.MkdirTemp("", "right-package-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(folder)
	for n, file := range files {
		if err := CheckMacProgram(file); err != nil {
			return fmt.Errorf("%s: %w", file, err)
		}
		if _, err := Run(Quick, "/usr/bin/ditto", file, filepath.Join(folder, "programs", fmt.Sprint(n), filepath.Base(file))); err != nil {
			return err
		}
	}
	archive := filepath.Join(folder, "programs.zip")
	if _, err := Run(Quick, "/usr/bin/ditto", "-c", "-k", filepath.Join(folder, "programs"), archive); err != nil {
		return err
	}
	account, err := NotaryAccount()
	if err != nil {
		return err
	}
	return Notarize(archive, account)
}
