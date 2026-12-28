package direct

import (
	_ "embed"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"
)

const publisher = "CN=Damned Ventures LLC"

var fingerprint = regexp.MustCompile(`^[a-f0-9]{64}$`)

// The installers are the ones published with Gate 0.6.39, with the product's settings in place of Gate's and one repair on Windows:
// a cleanup that fails after the update no longer undoes it.
//
//go:embed templates/install.sh
var posixInstaller string

//go:embed templates/install.ps1
var windowsInstaller string

type health struct {
	Path   string `json:"path"`
	Equals string `json:"equals"`
}

type accepted struct {
	Subject           string `json:"subject"`
	CertificateSha256 string `json:"certificateSha256"`
}

// The contracts are read by the installers and keep the order of their fields.
type posixContract struct {
	SchemaVersion     int      `json:"schemaVersion"`
	Generator         string   `json:"generator"`
	Product           string   `json:"product"`
	Repository        string   `json:"repository"`
	BootstrapVersion  string   `json:"bootstrapVersion"`
	InstallRootSubdir string   `json:"installRootSubdir"`
	ExecutablePath    string   `json:"executablePath"`
	Signers           []signer `json:"acceptedPosixManifestSigners"`
	MacosTeamID       string   `json:"macosTeamId"`
	PreflightArgs     []string `json:"preflightArgs"`
	PostSwapArgs      []string `json:"postSwapArgs"`
	StatusArgs        []string `json:"statusArgs"`
	Health            []health `json:"healthAssertions"`
	Sha256            string   `json:"contractSha256,omitempty"`
}

type windowsContract struct {
	SchemaVersion     int                 `json:"schemaVersion"`
	Generator         string              `json:"generator"`
	Product           string              `json:"product"`
	Repository        string              `json:"repository"`
	BootstrapVersion  string              `json:"bootstrapVersion"`
	InstallRootSubdir string              `json:"installRootSubdir"`
	Signers           map[string]accepted `json:"acceptedManifestSigners"`
	ExecutablePath    string              `json:"executablePath"`
	ActivationArgs    []string            `json:"activationArgs"`
	StatusArgs        []string            `json:"statusArgs"`
	Health            []health            `json:"healthAssertions"`
	PreflightArgs     []string            `json:"preflightArgs"`
	PostSwapArgs      []string            `json:"postSwapArgs"`
	WaitSeconds       int                 `json:"windowsSwitchWaitSeconds"`
	Sha256            string              `json:"contractSha256,omitempty"`
}

// digest is of the contract with its fields sorted.
func digest(contract any) string {
	var fields map[string]any
	if err := json.Unmarshal([]byte(compact(contract)), &fields); err != nil {
		panic(err)
	}
	return sum([]byte(compact(fields)))
}

// writeInstallers writes both installers. The Windows one accepts only the certificate that signed this release's catalog.
func (c *Config) writeInstallers(folder, certificate string) error {
	if !fingerprint.MatchString(certificate) {
		return fmt.Errorf("%q is not a certificate's fingerprint", certificate)
	}
	i, well := &c.Installer, []health{{"kind", c.Installer.ExpectedStatusKind}, {"status", c.Installer.ExpectedStatus}}
	posix := posixContract{SchemaVersion: 1, Generator: "rightkit-direct-bootstrap-posix", Product: c.Product, Repository: c.Repository,
		BootstrapVersion: c.BootstrapVersion, InstallRootSubdir: i.PosixRoot, ExecutablePath: c.program(false), Signers: i.PosixSigners,
		MacosTeamID: i.MacosTeamID, PreflightArgs: []string{}, PostSwapArgs: i.PostSwapArgs, StatusArgs: i.StatusArgs, Health: well}
	posix.Sha256 = digest(posix)
	windows := windowsContract{SchemaVersion: 1, Generator: "rightkit-direct-bootstrap", Product: c.Product, Repository: c.Repository,
		BootstrapVersion: c.BootstrapVersion, InstallRootSubdir: i.WindowsRoot, Signers: map[string]accepted{catalogSigner: {publisher, certificate}},
		ExecutablePath: c.program(true), ActivationArgs: i.ActivationArgs, StatusArgs: i.StatusArgs, Health: well, PreflightArgs: []string{},
		PostSwapArgs: i.PostSwapArgs, WaitSeconds: i.WindowsSwitchWaitSeconds}
	windows.Sha256 = digest(windows)

	base64ed := func(text string) string { return base64.StdEncoding.EncodeToString([]byte(text)) }
	shell := func(args []string) string {
		lines := ""
		for _, arg := range args {
			lines += `  set -- "$@" "$(rk_expand_arg '` + arg + `')"` + "\n"
		}
		return lines
	}
	power := func(args []string) string { return "@('" + strings.Join(args, "','") + "')" }
	keys := ""
	for n, s := range i.PosixSigners {
		keys += fmt.Sprintf(`  _pem="$WORK/manifest-signer-%d.pem"
  printf '%%s' '%s' | openssl base64 -d -A > "$_pem" 2>/dev/null || rk_die "Could not decode pinned manifest signer key"
  if openssl dgst -sha256 -verify "$_pem" -signature "$MANIFEST_SIG_PATH" "$MANIFEST_PATH" >/dev/null 2>&1; then _verified=1; fi
`, n, base64ed(s.PublicKeyPem))
	}
	for name, script := range map[string]string{
		"install.sh": strings.NewReplacer("@@CONTRACT@@", base64ed(compact(posix)), "@@PRODUCT@@", c.Product, "@@REPOSITORY@@", c.Repository,
			"@@BOOTSTRAP@@", c.BootstrapVersion, "@@ROOT@@", i.PosixRoot, "@@PROGRAM@@", c.program(false), "@@TEAM@@", i.MacosTeamID,
			"@@VARIABLE@@", strings.ToUpper(strings.ReplaceAll(c.Product, "-", "_")), "@@KEYS@@", keys, "@@KIND@@", i.ExpectedStatusKind,
			"@@STATUS@@", i.ExpectedStatus, "@@POST_SWAP_ARGS@@", shell(i.PostSwapArgs), "@@STATUS_ARGS@@", shell(i.StatusArgs)).Replace(posixInstaller),
		"install.ps1": strings.NewReplacer("@@CONTRACT@@", base64ed(compact(windows)), "@@PRODUCT@@", c.Product, "@@REPOSITORY@@", c.Repository,
			"@@ROOT@@", i.WindowsRoot, "@@PROGRAM@@", strings.ReplaceAll(c.program(true), "/", `\`), "@@ACTIVATION_ARGS@@", power(i.ActivationArgs),
			"@@POST_SWAP_ARGS@@", power(i.PostSwapArgs), "@@STATUS_ARGS@@", power(i.StatusArgs),
			"@@WAIT@@", fmt.Sprint(i.WindowsSwitchWaitSeconds)).Replace(windowsInstaller),
	} {
		end := "\n"
		if name == "install.ps1" {
			end = "\r\n"
		}
		if err := os.WriteFile(filepath.Join(folder, name), []byte(script+"# source-sha256:"+sum([]byte(script))+end), 0o755); err != nil {
			return err
		}
	}
	return nil
}
