package stepplugin

import (
	"errors"
	"fmt"
	"strconv"
	"strings"
	"time"
	"unicode"
)

const (
	sysDefaultS = 20
	psUTF8      = "[Console]::OutputEncoding = [Text.Encoding]::UTF8; "
	psClipboard = "$f = @(Get-Clipboard -Format FileDropList -ErrorAction " +
		"SilentlyContinue); $i = Get-Clipboard -Format Image -ErrorAction SilentlyContinue; " +
		"$t = Get-Clipboard -Raw -ErrorAction SilentlyContinue; $format = if ($f.Count -gt 0) " +
		"{ 'files' } elseif ($i) { 'image' } elseif ($t) { 'text' } else { '' }; " +
		"[pscustomobject]@{ format = $format; text = [string]$t; files = @($f | ForEach-Object " +
		"{ $_.FullName }) } | ConvertTo-Json -Compress"
	psWorkArea = "Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; " +
		"public static class WorkArea { " +
		"[StructLayout(LayoutKind.Sequential)] " +
		"public struct Rc { public int L; public int T; public int R; public int B; } " +
		"[DllImport(\"user32.dll\")] public static extern bool SetProcessDPIAware(); " +
		"[DllImport(\"user32.dll\")] " +
		"public static extern bool SystemParametersInfo(uint a, uint b, ref Rc c, uint d); }'; " +
		"[void][WorkArea]::SetProcessDPIAware(); $r = New-Object WorkArea+Rc; " +
		"[void][WorkArea]::SystemParametersInfo(48, 0, [ref]$r, 0); " +
		"[pscustomobject]@{ x = $r.L; y = $r.T; width = $r.R - $r.L; height = $r.B - $r.T } | " +
		"ConvertTo-Json -Compress"
	psElevated = "([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]" +
		"::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)"
)

func sysWait(p Params) time.Duration { return Budget(p, sysDefaultS) }

func onlyWindows(what string) error {
	if onWindows {
		return nil
	}
	return fmt.Errorf("`%s` reads Windows state and runs only on Windows", what)
}

func onlyMacOS(what string) error {
	if onMacOS {
		return nil
	}
	return fmt.Errorf("`%s` reads macOS state and runs only on macOS", what)
}

// PowerShell runs a script in Windows PowerShell with UTF-8 output and returns the trimmed stdout of one that exits 0.
func PowerShell(link *Link, script string, p Params) (string, error) {
	dir, err := System32("WindowsPowerShell")
	if err != nil {
		return "", err
	}
	program := join(join(dir, "v1.0"), "powershell.exe")
	ran, err := RunOK(link, program, []string{"-NoProfile", "-NonInteractive", "-Command", psUTF8 + script},
		sysWait(p), "powershell")
	if err != nil {
		return "", err
	}
	return strings.TrimSpace(ran.Stdout), nil
}

// psJSON is a PowerShell script whose answer is JSON; what names the answer in an error.
func psJSON(link *Link, script string, p Params, what string) (any, error) {
	text, err := PowerShell(link, script, p)
	if err != nil {
		return nil, err
	}
	value, err := ParseJSON(text)
	if err != nil {
		return nil, fmt.Errorf("the %s answer is not JSON: %v: %s", what, err, text)
	}
	return value, nil
}

func lineValue(text, prefix string) string {
	for _, line := range textLines(text) {
		if rest, ok := strings.CutPrefix(strings.TrimSpace(line), prefix); ok {
			return strings.TrimSpace(rest)
		}
	}
	return ""
}

func signature(product *Product, link *Link, p Params) (any, error) {
	path, err := product.Resolve(p)
	if err != nil {
		return nil, err
	}
	if !exists(path) {
		return nil, fmt.Errorf("%s does not exist", path)
	}
	if onWindows {
		script := "$s = Get-AuthenticodeSignature -LiteralPath '" + psQuote(path) + "'; [pscustomobject]@{ " +
			"valid = ($s.Status -eq 'Valid'); status = [string]$s.Status; publisher = if " +
			"($s.SignerCertificate) { $s.SignerCertificate.Subject } else { '' } } | " +
			"ConvertTo-Json -Compress"
		return psJSON(link, script, p, "signature")
	}
	run := func(program, label string, args ...string) (Ran, error) {
		return Run(link, program, args, nil, sysWait(p), label)
	}
	const codesign = "/usr/bin/codesign"
	verify, err := run(codesign, "codesign-verify", "--verify", "--deep", "--strict", path)
	if err != nil {
		return nil, err
	}
	detail, err := run(codesign, "codesign-detail", "-dvv", path)
	if err != nil {
		return nil, err
	}
	assess, err := run("/usr/sbin/spctl", "spctl", "-a", "-vv", "-t", "exec", path)
	if err != nil {
		return nil, err
	}
	staple, err := run("/usr/bin/xcrun", "stapler", "stapler", "validate", path)
	if err != nil {
		return nil, err
	}
	return map[string]any{
		"valid":     verify.Exit == 0,
		"team_id":   lineValue(detail.Stderr, "TeamIdentifier="),
		"publisher": lineValue(detail.Stderr, "Authority="),
		"notarised": strings.Contains(assess.Stderr, "Notarized Developer ID"),
		"stapled":   staple.Exit == 0,
	}, nil
}

func nvidiaSMI(link *Link, p Params) (any, error) {
	if err := onlyWindows("nvidia_smi"); err != nil {
		return nil, err
	}
	inSystem, err := System32("nvidia-smi.exe")
	if err != nil {
		return nil, err
	}
	program := ""
	for _, c := range []string{inSystem, `C:\Program Files\NVIDIA Corporation\NVSMI\nvidia-smi.exe`} {
		if isFile(c) {
			program = c
			break
		}
	}
	if program == "" {
		return nil, errors.New("nvidia-smi.exe is not installed")
	}
	ran, err := RunOK(link, program, []string{"--query-gpu=temperature.gpu,name", "--format=csv,noheader,nounits"},
		sysWait(p), "nvidia-smi")
	if err != nil {
		return nil, err
	}
	first := ""
	if all := textLines(ran.Stdout); len(all) > 0 {
		first = all[0]
	}
	temp, name, _ := strings.Cut(first, ",")
	celsius, ok := parseF64(strings.TrimSpace(temp))
	if !ok {
		return nil, fmt.Errorf("nvidia-smi gave no temperature: %s", first)
	}
	return map[string]any{"temperature_c": Float(celsius), "name": strings.TrimSpace(name)}, nil
}

func workArea(link *Link, p Params) (any, error) {
	if err := onlyWindows("work_area"); err != nil {
		return nil, err
	}
	return psJSON(link, psWorkArea, p, "work area")
}

func tokenElevated(link *Link, p Params) (any, error) {
	if onWindows {
		text, err := PowerShell(link, psElevated, p)
		if err != nil {
			return nil, err
		}
		return map[string]any{"elevated": strings.EqualFold(text, "true")}, nil
	}
	ran, err := RunOK(link, "/usr/bin/id", []string{"-u"}, sysWait(p), "id")
	if err != nil {
		return nil, err
	}
	return map[string]any{"elevated": strings.TrimSpace(ran.Stdout) == "0"}, nil
}

// regValue is reg.exe's answer, or nil when the value is not there.
func regValue(link *Link, key, name string, p Params) (*string, error) {
	program, err := System32("reg.exe")
	if err != nil {
		return nil, err
	}
	ran, err := Run(link, program, []string{"query", key, "/v", name}, nil, sysWait(p), "reg")
	if err != nil || ran.Exit != 0 {
		return nil, err
	}
	return &ran.Stdout, nil
}

// approvedDisabled reports whether a StartupApproved value's first byte is odd.
func approvedDisabled(text string) bool {
	words := strings.Fields(text)
	for i, w := range words {
		if w != "REG_BINARY" {
			continue
		}
		if i+1 >= len(words) || len(words[i+1]) < 2 {
			return false
		}
		first, err := strconv.ParseUint(words[i+1][:2], 16, 8)
		return err == nil && first&1 == 1
	}
	return false
}

func startupEntry(product *Product, link *Link, p Params) (any, error) {
	if onWindows {
		const current = `HKCU\Software\Microsoft\Windows\CurrentVersion`
		runKey, err := regValue(link, current+`\Run`, product.Name, p)
		if err != nil {
			return nil, err
		}
		approved, err := regValue(link, current+`\Explorer\StartupApproved\Run`, product.Name, p)
		if err != nil {
			return nil, err
		}
		present := runKey != nil
		disabled := approved != nil && approvedDisabled(*approved)
		return map[string]any{"enabled": present && !disabled, "present": present}, nil
	}
	if err := onlyMacOS("startup_entry"); err != nil {
		return nil, err
	}
	ran, err := RunOK(link, "/usr/bin/osascript",
		[]string{"-e", `tell application "System Events" to get the name of every login item`}, sysWait(p), "osascript")
	if err != nil {
		return nil, err
	}
	present := false
	for _, name := range strings.Split(ran.Stdout, ",") {
		if strings.TrimSpace(name) == product.Name {
			present = true
		}
	}
	return map[string]any{"enabled": present, "present": present}, nil
}

func clipboardRead(link *Link, p Params) (any, error) {
	if onWindows {
		return psJSON(link, psClipboard, p, "clipboard")
	}
	if err := onlyMacOS("clipboard_read"); err != nil {
		return nil, err
	}
	info, err := RunOK(link, "/usr/bin/osascript", []string{"-e", "clipboard info"}, sysWait(p), "osascript")
	if err != nil {
		return nil, err
	}
	has := func(s string) bool { return strings.Contains(info.Stdout, s) }
	format := ""
	switch {
	case has("furl"):
		format = "files"
	case has("PNGf") || has("TIFF"):
		format = "image"
	case has("utf8") || has("ut16") || has("TEXT"):
		format = "text"
	}
	text, err := RunOK(link, "/usr/bin/pbpaste", nil, sysWait(p), "pbpaste")
	if err != nil {
		return nil, err
	}
	return map[string]any{"format": format, "text": text.Stdout}, nil
}

// onlyASCII reports whether every rune is an ASCII letter or digit, or one of extra.
func onlyASCII(text, extra string) bool {
	for _, c := range text {
		alnum := 'a' <= c && c <= 'z' || 'A' <= c && c <= 'Z' || '0' <= c && c <= '9'
		if !alnum && !strings.ContainsRune(extra, c) {
			return false
		}
	}
	return true
}

func githubLatestRelease(product *Product, link *Link, p Params) (any, error) {
	repo, err := ReqStr(p, "repo")
	if err != nil {
		return nil, err
	}
	if strings.Count(repo, "/") != 1 || !onlyASCII(repo, "-_./") {
		return nil, fmt.Errorf("`repo` must be owner/name, got `%s`", repo)
	}
	curl := "/usr/bin/curl"
	if onWindows {
		if curl, err = System32("curl.exe"); err != nil {
			return nil, err
		}
	}
	ran, err := RunOK(link, curl, []string{
		"--silent", "--show-error", "--fail", "--max-time", "20",
		"-H", "Accept: application/vnd.github+json",
		"-H", "User-Agent: " + product.Plugin,
		"https://api.github.com/repos/" + repo + "/releases/latest",
	}, sysWait(p), "curl")
	if err != nil {
		return nil, err
	}
	release, err := ParseJSON(ran.Stdout)
	if err != nil {
		return nil, fmt.Errorf("GitHub's answer is not JSON: %v", err)
	}
	return map[string]any{
		"tag":          field(release, "tag_name"),
		"name":         field(release, "name"),
		"published_at": field(release, "published_at"),
		"url":          field(release, "html_url"),
	}, nil
}

func macosShortcutsList(link *Link, p Params) (any, error) {
	if err := onlyMacOS("macos_shortcuts_list"); err != nil {
		return nil, err
	}
	ran, err := RunOK(link, "/usr/bin/shortcuts", []string{"list"}, sysWait(p), "shortcuts")
	if err != nil {
		return nil, err
	}
	names := []string{}
	for _, line := range textLines(ran.Stdout) {
		if line = strings.TrimSpace(line); line != "" {
			names = append(names, line)
		}
	}
	return map[string]any{"shortcuts": names}, nil
}

// lettersOnly guards the word that goes into a script.
func lettersOnly(word string) bool {
	for _, c := range word {
		if !unicode.IsLetter(c) && !unicode.In(c, unicode.Nl, unicode.Other_Alphabetic) && c != '-' {
			return false
		}
	}
	return true
}

func dictionaryLookup(link *Link, p Params) (any, error) {
	if err := onlyMacOS("dictionary_lookup"); err != nil {
		return nil, err
	}
	word, err := ReqStr(p, "word")
	if err != nil {
		return nil, err
	}
	if !lettersOnly(word) {
		return nil, fmt.Errorf("`word` must be letters only, got `%s`", word)
	}
	script := "ObjC.import('CoreServices'); var w = '" + word + "'; var d = $.DCSCopyTextDefinition(null, " +
		"$(w), $.CFRangeMake(0, w.length)); d.isNil() ? '' : ObjC.unwrap(d)"
	ran, err := RunOK(link, "/usr/bin/osascript", []string{"-l", "JavaScript", "-e", script}, sysWait(p), "osascript")
	if err != nil {
		return nil, err
	}
	return map[string]any{"word": word, "text": strings.TrimSpace(ran.Stdout)}, nil
}

func tccQuery(link *Link, sql string, p Params) ([][]string, error) {
	home, err := UserHome()
	if err != nil {
		return nil, err
	}
	db := join(join(join(join(home, "Library"), "Application Support"), "com.apple.TCC"), "TCC.db")
	ran, err := RunOK(link, "/usr/bin/sqlite3", []string{"-readonly", "-separator", "|", db, sql}, sysWait(p), "sqlite3")
	if err != nil {
		return nil, err
	}
	rows := [][]string{}
	for _, line := range textLines(ran.Stdout) {
		if line != "" {
			rows = append(rows, strings.Split(line, "|"))
		}
	}
	return rows, nil
}

func tccState(product *Product, link *Link, p Params) (any, error) {
	if err := onlyMacOS("tcc_state"); err != nil {
		return nil, err
	}
	service, err := ReqStr(p, "service")
	if err != nil {
		return nil, err
	}
	kind, ok := map[string]string{
		"accessibility":    "kTCCServiceAccessibility",
		"screen_recording": "kTCCServiceScreenCapture",
		"automation":       "kTCCServiceAppleEvents",
		"full_disk_access": "kTCCServiceSystemPolicyAllFiles",
	}[service]
	if !ok {
		return nil, fmt.Errorf("`service` is not one %s uses: `%s`", product.Name, service)
	}
	sql := "select client, auth_value from access where service = '" + kind + "' and client like '" +
		product.BundlePrefix + "%'"
	rows, err := tccQuery(link, sql, p)
	if err != nil {
		return nil, err
	}
	has := map[string]bool{}
	for _, r := range rows {
		if len(r) > 1 {
			has[r[1]] = true
		}
	}
	state := "denied"
	switch {
	case has["2"]:
		state = "granted"
	case has["3"]:
		state = "limited"
	case len(has) == 0:
		state = "not_determined"
	}
	return map[string]any{"service": service, "state": state, "rows": len(rows)}, nil
}

// bundleIDShape guards a client name that goes into a Spotlight query.
func bundleIDShape(id string) bool { return id != "" && onlyASCII(id, ".-_") }

func tccEntriesForRemovedApps(link *Link, p Params) (any, error) {
	if err := onlyMacOS("tcc_entries_for_removed_apps"); err != nil {
		return nil, err
	}
	rows, err := tccQuery(link, "select distinct client from access where client not like '/%' and client not like "+
		"'com.apple.%' limit 300", p)
	if err != nil {
		return nil, err
	}
	entries := []string{}
	for _, r := range rows {
		if len(r) == 0 || !bundleIDShape(r[0]) {
			continue
		}
		query := "kMDItemCFBundleIdentifier == \"" + r[0] + "\""
		found, err := RunOK(link, "/usr/bin/mdfind", []string{query}, sysWait(p), "mdfind")
		if err != nil {
			return nil, err
		}
		if strings.TrimSpace(found.Stdout) == "" {
			entries = append(entries, r[0])
		}
	}
	return map[string]any{"entries": entries}, nil
}

func helperRegistration(product *Product, link *Link, p Params) (any, error) {
	if err := onlyMacOS("helper_registration"); err != nil {
		return nil, err
	}
	args := []string{"print", "system/" + product.HelperLabel}
	ran, err := Run(link, "/bin/launchctl", args, nil, sysWait(p), "launchctl")
	if err != nil {
		return nil, err
	}
	status := "not_registered"
	if ran.Exit == 0 {
		status = "registered"
	}
	return map[string]any{"status": status, "label": product.HelperLabel, "exit": ran.Exit}, nil
}
