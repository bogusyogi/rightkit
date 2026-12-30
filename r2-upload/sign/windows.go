package sign

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"time"
)

const (
	publisher   = "Damned Ventures LLC"
	timestamper = "http://timestamp.acs.microsoft.com"
)

// WindowsFile signs one program with Azure Artifact Signing and checks the result.
func WindowsFile(path string) error {
	signtool, err := signingTool("AZURE_SIGNTOOL_PATH", `Microsoft.Windows.SDK.BuildTools\bin\*\x64\signtool.exe`)
	if err != nil {
		return err
	}
	library, err := signingTool("AZURE_CODESIGN_DLIB_PATH", `Microsoft.ArtifactSigning.Client\bin\x64\Azure.CodeSigning.Dlib.dll`)
	if err != nil {
		return err
	}
	// Only the service account in AZURE_CLIENT_ID may answer: with its certificate, or in CI as the az login of that workflow run. The
	// others wait for a person, or hide the real error.
	excluded := []string{"ManagedIdentityCredential", "WorkloadIdentityCredential", "SharedTokenCacheCredential", "VisualStudioCredential",
		"VisualStudioCodeCredential", "AzurePowerShellCredential", "AzureDeveloperCliCredential", "InteractiveBrowserCredential"}
	if os.Getenv("AZURE_CLIENT_CERTIFICATE_PATH") != "" {
		excluded = append(excluded, "AzureCliCredential")
	}
	account := map[string]any{
		"Endpoint": os.Getenv("AZURE_ARTIFACT_SIGNING_ENDPOINT"), "CodeSigningAccountName": os.Getenv("AZURE_ARTIFACT_SIGNING_ACCOUNT"),
		"CertificateProfileName": os.Getenv("AZURE_ARTIFACT_SIGNING_PROFILE"),
		"ExcludeCredentials":     excluded,
	}
	for _, name := range []string{"AZURE_ARTIFACT_SIGNING_ENDPOINT", "AZURE_ARTIFACT_SIGNING_ACCOUNT", "AZURE_ARTIFACT_SIGNING_PROFILE", "AZURE_TENANT_ID", "AZURE_CLIENT_ID"} {
		if os.Getenv(name) == "" {
			return fmt.Errorf("%s is not set (a CI job sets it from a variable)", name)
		}
	}
	text, err := json.Marshal(account)
	if err != nil {
		return err
	}
	folder, err := os.MkdirTemp("", "right-package-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(folder)
	metadata := filepath.Join(folder, "metadata.json")
	if err := os.WriteFile(metadata, text, 0o600); err != nil {
		return err
	}
	// Azure and its timestamp service now and then fail one request.
	for try := 1; ; try++ {
		_, err = Run(Quick, signtool, "sign", "/fd", "SHA256", "/tr", timestamper, "/td", "SHA256", "/dlib", library, "/dmdf", metadata, path)
		if err == nil || try == 3 {
			break
		}
		time.Sleep(time.Duration(try) * 5 * time.Second)
	}
	if err != nil {
		return err
	}
	return CheckWindowsFile(path)
}

// HasSigntool says whether this machine has the tool CheckWindowsFile uses.
func HasSigntool() bool {
	_, err := signingTool("AZURE_SIGNTOOL_PATH", `Microsoft.Windows.SDK.BuildTools\bin\*\x64\signtool.exe`)
	return err == nil
}

// CheckWindowsFile asks Windows itself whether it trusts the file, and whose it says it is.
func CheckWindowsFile(path string) error {
	signtool, err := signingTool("AZURE_SIGNTOOL_PATH", `Microsoft.Windows.SDK.BuildTools\bin\*\x64\signtool.exe`)
	if err != nil {
		return err
	}
	text, err := Run(Quick, signtool, "verify", "/pa", "/v", path)
	if err != nil {
		return err
	}
	return checkVerification(text, filepath.Base(path))
}

var issuedTo = regexp.MustCompile(`(?m)Issued to: *(.+?)\s*$`)

func checkVerification(text, name string) error {
	chain, _, stamped := strings.Cut(text, "The signature is timestamped")
	if !stamped {
		return fmt.Errorf("the signature of %s has no timestamp, so it would stop being valid", name)
	}
	names := issuedTo.FindAllStringSubmatch(chain, -1)
	if len(names) == 0 || names[len(names)-1][1] != publisher {
		return fmt.Errorf("%s is not signed by %s", name, publisher)
	}
	return nil
}

// MakeAppx finds the program that makes MSIX packages: beside signtool, or in an installed Windows SDK.
func MakeAppx() (string, error) {
	if signtool := os.Getenv("AZURE_SIGNTOOL_PATH"); signtool != "" && os.Getenv("MAKEAPPX_PATH") == "" {
		if beside := filepath.Join(filepath.Dir(signtool), "makeappx.exe"); MustBeFile(beside) == nil {
			return beside, nil
		}
	}
	path, err := signingTool("MAKEAPPX_PATH", `Microsoft.Windows.SDK.BuildTools\bin\*\x64\makeappx.exe`)
	if err == nil || os.Getenv("MAKEAPPX_PATH") != "" {
		return path, err
	}
	found, _ := filepath.Glob(filepath.Join(os.Getenv("ProgramFiles(x86)"), "Windows Kits", "10", "bin", "10.*", "x64", "makeappx.exe"))
	if len(found) == 0 {
		return "", err
	}
	return found[len(found)-1], nil
}

func signingTool(setting, usual string) (string, error) {
	if path := os.Getenv(setting); path != "" {
		return path, MustBeFile(path)
	}
	found, _ := filepath.Glob(filepath.Join(os.Getenv("LOCALAPPDATA"), "AzureArtifactSigningTools", usual))
	if len(found) == 0 {
		return "", fmt.Errorf("%s is not installed, and %s does not say where it is", filepath.Base(usual), setting)
	}
	return found[len(found)-1], nil
}
