package pack

import (
	"crypto/ed25519"
	"debug/macho"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"time"

	r2upload "github.com/bogusyogi/rightkit/r2-upload"
)

// ready is what is known once everything that can be checked quickly has been.
type ready struct {
	info
	signer
	hosts  []string // aarch64, x86_64
	keys   map[[8]byte]ed25519.PublicKey
	key    *updaterKey
	notary []string
}

func (j *Job) checkMac(scratch string) (*ready, error) {
	if runtime.GOOS != "darwin" {
		return nil, errors.New("a Mac app is packaged on a Mac")
	}
	if j.Config.Mac == nil {
		return nil, errors.New("the settings have no mac part")
	}
	about, err := readInfo(j.App)
	if err != nil {
		return nil, err
	}
	r := &ready{info: about, signer: signer{j.identity}}
	if r.identity == "" {
		r.identity = developerID
	}
	main := filepath.Join(j.App, "Contents", "MacOS", r.Program)
	if r.hosts, err = hostsOf(main); err != nil {
		return nil, err
	}
	if err := r2upload.CheckFolderHasNoQACode(j.App); err != nil {
		return nil, err
	}
	programs, err := programsIn(j.App)
	if err != nil {
		return nil, err
	}
	if err := checkSigningSettings(j.App, j.Config.Mac, programs); err != nil {
		return nil, err
	}
	if j.Config.Mac.Updater != "" {
		r.keys, r.key, err = j.updaterKeys(main)
	}
	if err = errors.Join(err, r.try(scratch)); err != nil {
		return nil, err
	}
	if r.real() {
		if r.notary, err = notaryAccount(); err != nil {
			return nil, err
		}
	}
	return r, nil
}

// hostsOf reads which processors the main program runs on.
func hostsOf(program string) ([]string, error) {
	var cpus []macho.Cpu
	if fat, err := macho.OpenFat(program); err == nil {
		defer fat.Close()
		for _, arch := range fat.Arches {
			cpus = append(cpus, arch.Cpu)
		}
	} else {
		thin, err := macho.Open(program)
		if err != nil {
			return nil, fmt.Errorf("%s is not a Mac program: %w", filepath.Base(program), err)
		}
		defer thin.Close()
		cpus = append(cpus, thin.Cpu)
	}
	var hosts []string
	for cpu, name := range map[macho.Cpu]string{macho.CpuArm64: "aarch64", macho.CpuAmd64: "x86_64"} {
		if slices.Contains(cpus, cpu) {
			hosts = append(hosts, name)
		}
	}
	slices.Sort(hosts)
	if len(hosts) != len(cpus) || len(hosts) == 0 {
		return nil, fmt.Errorf("%s is built for processors this does not know: %v", filepath.Base(program), cpus)
	}
	return hosts, nil
}

func (j *Job) packMac(scratch, sealed string) (*contents, error) {
	r, err := j.checkMac(scratch)
	if err != nil {
		return nil, err
	}
	app := filepath.Join(scratch, r.Name+".app")
	if _, err := run(quick, "/usr/bin/ditto", j.App, app); err != nil {
		return nil, err
	}
	j.Log("signing " + r.Name + " " + r.Version)
	if err := r.signApp(app, j.Config.Mac); err != nil {
		return nil, err
	}
	if r.real() {
		j.Log("Apple is checking the app")
		archive := filepath.Join(scratch, "app.zip")
		if _, err := run(quick, "/usr/bin/ditto", "-c", "-k", "--keepParent", app, archive); err != nil {
			return nil, err
		}
		if err := r.notarize(archive, app); err != nil {
			return nil, err
		}
	}

	arch := map[bool]string{true: "universal", false: r.hosts[0]}[len(r.hosts) > 1]
	image := fmt.Sprintf("%s_%s_%s.dmg", r.Name, r.Version, strings.ReplaceAll(arch, "x86_64", "x64"))
	updater := r.Name + ".app.tar.gz"
	j.Log("making " + image)
	if err := makeImage(app, filepath.Join(sealed, image), j.Config.Mac.Background, scratch); err != nil {
		return nil, err
	}
	if err := r.sign(filepath.Join(sealed, image)); err != nil {
		return nil, err
	}
	if err := r.check(filepath.Join(sealed, image), "", "", false); err != nil {
		return nil, fmt.Errorf("%s: %w", image, err)
	}
	if r.real() {
		j.Log("Apple is checking the disk image")
		if err := r.notarize(filepath.Join(sealed, image), filepath.Join(sealed, image)); err != nil {
			return nil, err
		}
	}

	public, private := j.Config.App+"/installers/mac/current/", j.Config.App+"/updates/mac/current/"
	made := &contents{version: r.Version, platform: "mac", files: []sealedFile{{Role: "installer", Name: image}},
		patch: []route{{Role: "installer", Name: image, Key: public + j.Config.Mac.Installer}}}
	if j.Config.Mac.Updater == "" {
		return made, nil
	}
	if _, err := run(quick, "/usr/bin/tar", "-czf", filepath.Join(sealed, updater), "-C", scratch, r.Name+".app/Contents"); err != nil {
		return nil, err
	}
	if err := signAndCheckUpdater(filepath.Join(sealed, updater), r.key, r.keys); err != nil {
		return nil, err
	}
	made.files = append(made.files, sealedFile{Role: "updater", Name: updater}, sealedFile{Role: "updater-signature", Name: updater + ".sig"})
	for _, host := range r.hosts {
		made.patch = append(made.patch, route{"updater", updater, updater + ".sig", public + j.Config.Mac.Updater, "darwin-" + host})
		made.update = append(made.update, route{"updater", updater, updater + ".sig", private + j.Config.Mac.Updater, "darwin-" + host})
	}
	return made, nil
}

// notaryAccounts lists the ways to sign in to Apple's notary: this Mac's saved sign-in, then the three values a CI job sets.
// The saved one comes first because a terminal can carry old values that no longer work.
func notaryAccounts() [][]string {
	accounts := [][]string{{"--keychain-profile", "apple-dev-notary"}}
	key, id, issuer := os.Getenv("APPLE_API_KEY_PATH"), os.Getenv("APPLE_API_KEY"), os.Getenv("APPLE_API_ISSUER")
	if key != "" && id != "" && issuer != "" {
		accounts = append(accounts, []string{"--key", key, "--key-id", id, "--issuer", issuer})
	}
	return accounts
}

func notaryAccount() ([]string, error) {
	var problems error
	for _, account := range notaryAccounts() {
		_, err := run(quick, "/usr/bin/xcrun", append([]string{"notarytool", "history", "--output-format", "json"}, account...)...)
		if err == nil {
			return account, nil
		}
		problems = errors.Join(problems, err)
	}
	return nil, fmt.Errorf("Apple's notary does not accept this machine's sign-in (a CI job sets APPLE_API_KEY_PATH, APPLE_API_KEY and APPLE_API_ISSUER): %w", problems)
}

// notarize has Apple check a file, and puts Apple's answer in target so a Mac can open it without a network.
func (r *ready) notarize(file, target string) error {
	text, err := run(2*time.Hour, "/usr/bin/xcrun", append([]string{"notarytool", "submit", file, "--wait", "--output-format", "json"}, r.notary...)...)
	var answer struct{ ID, Status string }
	if problem := json.Unmarshal([]byte(text), &answer); problem != nil || answer.ID == "" {
		return errors.Join(fmt.Errorf("Apple's notary gave no answer for %s", filepath.Base(file)), err)
	}
	if answer.Status != "Accepted" {
		reasons, _ := run(quick, "/usr/bin/xcrun", append([]string{"notarytool", "log", answer.ID}, r.notary...)...)
		return fmt.Errorf("Apple refused %s (%s): %s", filepath.Base(file), answer.Status, reasons)
	}
	// Apple's servers can take a moment to hand out the ticket they have just made.
	for try := 1; ; try++ {
		_, err = run(quick, "/usr/bin/xcrun", "stapler", "staple", target)
		if err == nil || try == 6 {
			break
		}
		time.Sleep(10 * time.Second)
	}
	if err != nil {
		return err
	}
	_, err = run(quick, "/usr/bin/xcrun", "stapler", "validate", target)
	return err
}

// makeImage makes the disk image. Nothing appears on the screen.
func makeImage(app, out, background, scratch string) (err error) {
	name := strings.TrimSuffix(filepath.Base(app), ".app")
	stage, mount, draft := filepath.Join(scratch, "stage"), filepath.Join(scratch, "mount"), filepath.Join(scratch, "draft.dmg")
	for _, dir := range []string{stage, mount} {
		if err := os.Mkdir(dir, 0o755); err != nil {
			return err
		}
	}
	if _, err := run(quick, "/usr/bin/ditto", app, filepath.Join(stage, name+".app")); err != nil {
		return err
	}
	if err := os.Symlink("/Applications", filepath.Join(stage, "Applications")); err != nil {
		return err
	}
	picture := ""
	if background != "" {
		picture = ".background/" + filepath.Base(background)
		if err := os.Mkdir(filepath.Join(stage, ".background"), 0o755); err != nil {
			return err
		}
		if _, err := run(quick, "/bin/cp", background, filepath.Join(stage, picture)); err != nil {
			return err
		}
	}
	// hdiutil makes the image just big enough for the folder, so the layout's room is kept with an empty file of its size.
	if err := os.WriteFile(filepath.Join(stage, ".DS_Store"), make([]byte, 64<<10), 0o644); err != nil {
		return err
	}
	hdiutil := func(args ...string) error { _, err := run(quick, "/usr/bin/hdiutil", args...); return err }
	if err := hdiutil("create", "-fs", "HFS+", "-format", "UDRW", "-volname", name, "-srcfolder", stage, draft); err != nil {
		return err
	}
	if err := hdiutil("attach", "-readwrite", "-nobrowse", "-noautoopen", "-mountpoint", mount, draft); err != nil {
		return err
	}
	problem := writeLayout(mount, name, picture)
	// Spotlight may be reading the volume for a moment after it appears.
	for try := 1; ; try++ {
		args := []string{"detach", mount}
		if try > 5 {
			args = append(args, "-force")
		}
		if err = hdiutil(args...); err == nil || try == 8 {
			break
		}
		time.Sleep(time.Second)
	}
	if err := errors.Join(problem, err); err != nil {
		return err
	}
	if err := hdiutil("convert", draft, "-format", "UDZO", "-imagekey", "zlib-level=9", "-o", out); err != nil {
		return err
	}
	return hdiutil("verify", out)
}

func writeLayout(mount, volume, picture string) error {
	var link []byte
	if picture != "" {
		var nodes [3]node
		for i, path := range []string{mount, filepath.Join(mount, ".background"), filepath.Join(mount, picture)} {
			var err error
			if nodes[i], err = nodeOf(path); err != nil {
				return err
			}
		}
		link = alias(mount, volume, picture, nodes[0], nodes[1], nodes[2])
	}
	return os.WriteFile(filepath.Join(mount, ".DS_Store"), dsStore(volume+".app", link), 0o644)
}
