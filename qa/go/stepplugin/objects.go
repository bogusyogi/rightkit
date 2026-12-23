package stepplugin

import (
	"errors"
	"fmt"
	"io/fs"
	"math"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"
)

const (
	objectDefaultS     = 40
	objectOwnInput     = 8 * time.Second
	objectMaxFileKB    = 64 * 1024
	objectReadyMs      = 20_000
	objectClipboardKey = "clipboard"
)

// ObjectKinds are the kinds ObjectsStep answers.
var ObjectKinds = []string{
	"qa_browser",
	"qa_clipboard",
	"qa_dialog",
	"qa_files",
	"qa_folder_window",
	"qa_input",
	"qa_window",
}

type scriptLang int

const (
	langPS scriptLang = iota
	langJXA
	langApple
)

// heldObject is what a journey made and has not removed yet.
type heldObject struct {
	info   any
	dir    string
	child  string
	leaves []string
	tail   string
	state  any
}

// Not safe for concurrent use, like the Link every step needs.
var (
	heldObjects  = map[string]heldObject{}
	objectInput  time.Time
	objectSerial uint64
)

func needObject(key string) (heldObject, error) {
	object, ok := heldObjects[key]
	if !ok {
		return heldObject{}, fmt.Errorf("`%s` was not opened by this journey", key)
	}
	return object, nil
}

func unopened(key string) error {
	if _, ok := heldObjects[key]; ok {
		return fmt.Errorf("`%s` is already open in this journey", key)
	}
	return nil
}

func withCleanup(why, cleanup error) error {
	if cleanup == nil {
		return why
	}
	return fmt.Errorf("%v; cleanup: %v", why, cleanup)
}

func copyInfo(info any) map[string]any {
	out := map[string]any{}
	if m, ok := info.(map[string]any); ok {
		for k, v := range m {
			out[k] = v
		}
	}
	return out
}

func objectToken(product *Product) string {
	objectSerial++
	return fmt.Sprintf("zz-%s-%d-%d-%d", product.QA, os.Getpid(), time.Now().UnixMilli(), objectSerial)
}

func objectTempFolder(product *Product, purpose string) (string, error) {
	dir := join(os.TempDir(), objectToken(product)+"-"+purpose)
	// Owner only: the folder can hold the owner's clipboard.
	if err := os.Mkdir(dir, 0o700); err != nil {
		return "", fmt.Errorf("create %s: %v", dir, err)
	}
	return dir, nil
}

func appleQuote(text string) string {
	return `"` + strings.ReplaceAll(strings.ReplaceAll(text, `\`, `\\`), `"`, `\"`) + `"`
}

func flatText(value any) (string, error) {
	switch x := value.(type) {
	case string:
		return x, nil
	case []any:
		lines := make([]string, len(x))
		for i, item := range x {
			line, err := flatText(item)
			if err != nil {
				return "", err
			}
			lines[i] = line
		}
		return strings.Join(lines, "\n"), nil
	}
	text, err := marshal(value)
	return string(text), err
}

// composeScript puts the step's values in front of body as data of the script's own language.
func composeScript(lang scriptLang, args map[string]any, body string) (string, error) {
	if lang == langApple {
		keys := make([]string, 0, len(args))
		for k := range args {
			keys = append(keys, k)
		}
		sort.Strings(keys)
		var set strings.Builder
		for _, k := range keys {
			text, err := flatText(args[k])
			if err != nil {
				return "", err
			}
			fmt.Fprintf(&set, "set qa_%s to %s\n", k, appleQuote(text))
		}
		return set.String() + body, nil
	}
	text, err := marshal(args)
	if err != nil {
		return "", err
	}
	if lang == langPS {
		return "$ErrorActionPreference = 'Stop'; [Console]::OutputEncoding = [Text.Encoding]::UTF8;\n" +
			"$a = ConvertFrom-Json '" + psQuote(string(text)) + "'\n" + body, nil
	}
	return "const A = " + string(text) + ";\n" + body, nil
}

func scriptCommand(lang scriptLang, full string) (string, []string, error) {
	switch lang {
	case langPS:
		dir, err := System32("WindowsPowerShell")
		if err != nil {
			return "", nil, err
		}
		return join(join(dir, "v1.0"), "powershell.exe"),
			[]string{"-NoProfile", "-NonInteractive", "-STA", "-Command", full}, nil
	case langJXA:
		return "/usr/bin/osascript", []string{"-l", "JavaScript", "-e", full}, nil
	}
	return "/usr/bin/osascript", []string{"-e", full}, nil
}

func runScript(link *Link, lang scriptLang, body string, args map[string]any, p Params) (any, error) {
	full, err := composeScript(lang, args, body)
	if err != nil {
		return nil, err
	}
	program, list, err := scriptCommand(lang, full)
	if err != nil {
		return nil, err
	}
	ran, err := Run(link, program, list, nil, Budget(p, objectDefaultS), "qa-script")
	if err != nil {
		// Run's error holds the script, and the script can hold a secret.
		return nil, errors.New("a QA script did not finish in time")
	}
	if ran.Exit != 0 {
		return nil, fmt.Errorf("a QA script exited %d: %s", ran.Exit, strings.TrimSpace(ran.Stderr))
	}
	text := strings.TrimSpace(ran.Stdout)
	if text == "" {
		return nil, nil
	}
	value, err := ParseJSON(text)
	if err != nil {
		return nil, fmt.Errorf("the script answer is not JSON: %v: %s", err, text)
	}
	return value, nil
}

func folderRoot(name string) (string, error) {
	object, err := needObject("files:" + name)
	if err != nil {
		return "", err
	}
	if object.dir == "" {
		return "", fmt.Errorf("`%s` has no folder", name)
	}
	return object.dir, nil
}

func insideFolder(root, relative string) (string, error) {
	path, err := Under(root, relative)
	if err != nil {
		return "", err
	}
	return filepath.Clean(path), nil
}

// ownedPath is a path in a folder this journey made; an empty sub is the folder itself.
func ownedPath(folder, sub string) (string, error) {
	root, err := folderRoot(folder)
	if err != nil || sub == "" {
		return root, err
	}
	return insideFolder(root, sub)
}

func baseFolder(name string) (string, error) {
	sub := ""
	switch name {
	case "temp":
		return os.TempDir(), nil
	case "home":
	case "downloads":
		sub = "Downloads"
	case "desktop":
		sub = "Desktop"
	case "documents":
		sub = "Documents"
	default:
		return "", fmt.Errorf("`base` must be home, downloads, desktop, documents or temp, got `%s`", name)
	}
	home, err := UserHome()
	if err != nil || sub == "" {
		return home, err
	}
	return join(home, sub), nil
}

// realDir says whether an entry is a folder to go into. A link or a Windows reparse point is not, so nothing outside
// the journey's folder is listed or removed.
func realDir(entry fs.DirEntry) bool {
	return entry.Type()&(fs.ModeSymlink|fs.ModeIrregular) == 0 && entry.IsDir()
}

func walkFolder(dir, prefix string, out *[]string) error {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return fmt.Errorf("read %s: %v", dir, err)
	}
	for _, entry := range entries {
		name := prefix + lossy([]byte(entry.Name()))
		if !realDir(entry) {
			*out = append(*out, name)
			continue
		}
		*out = append(*out, name+"/")
		if err := walkFolder(join(dir, entry.Name()), name+"/", out); err != nil {
			return err
		}
	}
	return nil
}

// sweepFolder removes the files named in leaves and the folders that are then empty, and nothing else.
func sweepFolder(dir string, leaves map[string]bool) error {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return fmt.Errorf("read %s: %v", dir, err)
	}
	var outcome error
	keep := func(err error) {
		if outcome == nil {
			outcome = err
		}
	}
	for _, entry := range entries {
		path := join(dir, entry.Name())
		if realDir(entry) {
			keep(sweepFolder(path, leaves))
		} else if leaves[entry.Name()] {
			if err := os.Remove(path); err != nil {
				keep(fmt.Errorf("remove %s: %v", path, err))
			}
		}
	}
	if err := os.Remove(dir); err != nil {
		keep(fmt.Errorf("%s still holds something the journey did not make: %v", dir, err))
	}
	return outcome
}

func sweepObject(dir string, leaves []string) error {
	named := map[string]bool{}
	for _, leaf := range leaves {
		named[leaf] = true
	}
	return sweepFolder(dir, named)
}

// removeMade removes a whole temporary folder this process made.
func removeMade(dir string) error {
	if !exists(dir) {
		return nil
	}
	entries, err := os.ReadDir(dir)
	if err != nil {
		return fmt.Errorf("read %s: %v", dir, err)
	}
	for _, entry := range entries {
		path := join(dir, entry.Name())
		if realDir(entry) {
			if err := removeMade(path); err != nil {
				return err
			}
		} else if err := os.Remove(path); err != nil {
			return fmt.Errorf("remove %s: %v", path, err)
		}
	}
	if err := os.Remove(dir); err != nil {
		return fmt.Errorf("remove %s: %v", dir, err)
	}
	return nil
}

func fillFolder(dirs, files []string, line string, kb uint64) error {
	for _, dir := range dirs {
		if err := os.MkdirAll(dir, 0o777); err != nil {
			return fmt.Errorf("create %s: %v", dir, err)
		}
	}
	size := int(kb * 1024)
	content := []byte(strings.Repeat(line, size/len(line)+1)[:size])
	for _, file := range files {
		parent := filepath.Dir(file)
		if err := os.MkdirAll(parent, 0o777); err != nil {
			return fmt.Errorf("create %s: %v", parent, err)
		}
		if err := os.WriteFile(file, content, 0o666); err != nil {
			return fmt.Errorf("write %s: %v", file, err)
		}
	}
	return nil
}

func makeFiles(product *Product, key string, p Params) (any, error) {
	if err := unopened(key); err != nil {
		return nil, err
	}
	token := objectToken(product)
	colour := fmt.Sprintf("#%06x", time.Now().UnixMilli()%0x00ffffff)
	base, ok := StrOf(p, "base")
	if !ok {
		base = "temp"
	}
	parent, err := baseFolder(base)
	if err != nil {
		return nil, err
	}
	root := filepath.Clean(join(parent, token))
	given, err := U64Of(p, "size_kb")
	if err != nil {
		return nil, err
	}
	kb := uint64(1)
	if given != nil {
		kb = min(*given, objectMaxFileKB)
	}
	names, err := StrList(p, "dirs")
	if err != nil {
		return nil, err
	}
	dirs := []string{}
	for _, name := range names {
		dir, err := insideFolder(root, name)
		if err != nil {
			return nil, err
		}
		dirs = append(dirs, dir)
	}
	names, err = StrList(p, "files")
	if err != nil {
		return nil, err
	}
	made := []string{}
	leaves := []string{".DS_Store", "desktop.ini", "Thumbs.db"}
	for _, name := range names {
		path, err := insideFolder(root, strings.ReplaceAll(name, "{token}", token))
		if err != nil {
			return nil, err
		}
		leaves = append(leaves, filepath.Base(path))
		made = append(made, path)
	}
	if err := os.Mkdir(root, 0o777); err != nil {
		return nil, fmt.Errorf("create %s: %v", root, err)
	}
	if err := fillFolder(dirs, made, token+"\n", kb); err != nil {
		return nil, withCleanup(err, sweepObject(root, leaves))
	}
	heldObjects[key] = heldObject{dir: root, leaves: leaves}
	return map[string]any{"path": root, "token": token, "colour": colour, "files": made}, nil
}

func qaFiles(product *Product, p Params) (any, error) {
	name, err := ReqStr(p, "name")
	if err != nil {
		return nil, err
	}
	key := "files:" + name
	action, err := ReqStr(p, "action")
	if err != nil {
		return nil, err
	}
	switch action {
	case "make":
		return makeFiles(product, key, p)
	case "list":
		sub, _ := StrOf(p, "sub")
		root, err := ownedPath(name, sub)
		if err != nil {
			return nil, err
		}
		entries := []string{}
		if err := walkFolder(root, "", &entries); err != nil {
			return nil, err
		}
		sort.Strings(entries)
		return map[string]any{"path": root, "entries": entries}, nil
	case "remove":
		object, ok := heldObjects[key]
		if !ok {
			return map[string]any{"removed": false}, nil
		}
		if object.dir == "" {
			return nil, fmt.Errorf("`%s` has no folder", name)
		}
		if err := sweepObject(object.dir, object.leaves); err != nil {
			return nil, err
		}
		delete(heldObjects, key)
		return map[string]any{"removed": true}, nil
	}
	return nil, fmt.Errorf("`action` must be make, list or remove, got `%s`", action)
}

func clipItems(p Params) ([]any, error) {
	items, ok := p["items"].([]any)
	if !ok || len(items) == 0 {
		return nil, errors.New("the step needs a non-empty `items` array")
	}
	out := []any{}
	for _, item := range items {
		if _, ok := item.(map[string]any); !ok {
			return nil, errors.New("each item is a table")
		}
		one := copyInfo(item)
		kind, err := ReqStr(one, "type")
		if err != nil {
			return nil, err
		}
		switch kind {
		case "text", "secret", "rich":
			if _, err := ReqStr(one, "text"); err != nil {
				return nil, err
			}
		case "file":
			folder, err := ReqStr(one, "folder")
			if err != nil {
				return nil, err
			}
			file, err := ReqStr(one, "file")
			if err != nil {
				return nil, err
			}
			path, err := ownedPath(folder, file)
			if err != nil {
				return nil, err
			}
			one["path"] = path
		default:
			return nil, fmt.Errorf("unknown clipboard item type `%s`", kind)
		}
		out = append(out, one)
	}
	return out, nil
}

func saveClipboard(product *Product, link *Link, p Params) error {
	dir, err := objectTempFolder(product, "clipboard")
	if err != nil {
		return err
	}
	args := map[string]any{"file": join(dir, "saved")}
	if _, err := runScript(link, objectLang, clipSaveScript, args, p); err != nil {
		return withCleanup(err, removeMade(dir))
	}
	heldObjects[objectClipboardKey] = heldObject{dir: dir}
	return nil
}

func qaClipboard(product *Product, link *Link, p Params) (any, error) {
	if !onWindows && !onMacOS {
		return nil, errors.New("`qa_clipboard` runs only on Windows and macOS")
	}
	action, err := ReqStr(p, "action")
	if err != nil {
		return nil, err
	}
	switch action {
	case "put":
		items, err := clipItems(p)
		if err != nil {
			return nil, err
		}
		if _, ok := heldObjects[objectClipboardKey]; !ok {
			if err := saveClipboard(product, link, p); err != nil {
				return nil, err
			}
		}
		if _, err := runScript(link, objectLang, clipPutScript, map[string]any{"items": items}, p); err != nil {
			return nil, err
		}
		return map[string]any{"put": len(items)}, nil
	case "read":
		if _, err := needObject(objectClipboardKey); err != nil {
			return nil, err
		}
		if !onMacOS {
			return nil, errors.New("`read` runs only on macOS")
		}
		return runScript(link, langJXA, clipReadScript, map[string]any{}, p)
	case "restore":
		object, ok := heldObjects[objectClipboardKey]
		if !ok {
			return map[string]any{"restored": false}, nil
		}
		if object.dir == "" {
			return nil, errors.New("the saved clipboard has no folder")
		}
		file := join(object.dir, "saved")
		if _, err := runScript(link, objectLang, clipRestoreScript, map[string]any{"file": file}, p); err != nil {
			return nil, fmt.Errorf("%v; the owner's clipboard is in %s", err, file)
		}
		if err := removeMade(object.dir); err != nil {
			return nil, err
		}
		delete(heldObjects, objectClipboardKey)
		return map[string]any{"restored": true}, nil
	}
	return nil, fmt.Errorf("`action` must be put, read or restore, got `%s`", action)
}

// takeLine removes the whole lines from tail and returns the last of them.
func takeLine(tail *string) (string, bool) {
	end := strings.LastIndexByte(*tail, '\n')
	if end < 0 {
		return "", false
	}
	whole := (*tail)[:end]
	*tail = (*tail)[end+1:]
	if whole == "" {
		return "", false
	}
	whole = strings.TrimSuffix(whole, "\n")
	return strings.TrimSuffix(whole[strings.LastIndexByte(whole, '\n')+1:], "\r"), true
}

func openWindow(product *Product, link *Link, key string, p Params) (any, error) {
	if err := unopened(key); err != nil {
		return nil, err
	}
	args := map[string]any{"token": objectToken(product)}
	for _, side := range []struct {
		name string
		n    uint64
	}{{"x", 120}, {"y", 120}, {"width", 640}, {"height", 420}} {
		given, err := U64Of(p, side.name)
		if err != nil {
			return nil, err
		}
		if given != nil {
			side.n = *given
		}
		args[side.name] = side.n
	}
	full, err := composeScript(objectLang, args, windowScript)
	if err != nil {
		return nil, err
	}
	program, list, err := scriptCommand(objectLang, full)
	if err != nil {
		return nil, err
	}
	child, err := link.Start(program, list, false, "qa-window")
	if err != nil {
		return nil, err
	}
	var info any
	answer, why := link.Read(child.ID, "line", objectReadyMs)
	if why == nil {
		text, _ := field(answer, "text").(string)
		if info, why = ParseJSON(strings.TrimSpace(text)); why != nil {
			why = fmt.Errorf("the scratch window did not become ready: %v", why)
		}
	}
	if why != nil {
		_, cleanup := link.Kill(child.ID)
		return nil, withCleanup(why, cleanup)
	}
	heldObjects[key] = heldObject{info: info, child: child.ID}
	return info, nil
}

func readWindow(link *Link, key string) (any, error) {
	object, err := needObject(key)
	if err != nil {
		return nil, err
	}
	if object.child == "" {
		return nil, fmt.Errorf("`%s` has no process", key)
	}
	answer, err := link.Read(object.child, "any", 50)
	if err != nil {
		return nil, err
	}
	text, _ := field(answer, "text").(string)
	object.tail += text
	if line, ok := takeLine(&object.tail); ok {
		state, err := ParseJSON(strings.TrimSpace(line))
		if err != nil {
			return nil, fmt.Errorf("the window state is not JSON: %v", err)
		}
		object.state = state
	}
	heldObjects[key] = object
	if object.state == nil {
		return nil, errors.New("the scratch window has not reported yet")
	}
	return object.state, nil
}

func qaWindow(product *Product, link *Link, p Params) (any, error) {
	if !onWindows && !onMacOS {
		return nil, errors.New("`qa_window` runs only on Windows and macOS")
	}
	name, err := ReqStr(p, "name")
	if err != nil {
		return nil, err
	}
	key := "window:" + name
	action, err := ReqStr(p, "action")
	if err != nil {
		return nil, err
	}
	switch action {
	case "open":
		return openWindow(product, link, key, p)
	case "read":
		return readWindow(link, key)
	case "close":
		object, ok := heldObjects[key]
		if !ok {
			return map[string]any{"closed": false}, nil
		}
		if object.child != "" {
			if _, err := link.Kill(object.child); err != nil {
				return nil, err
			}
		}
		delete(heldObjects, key)
		return map[string]any{"closed": true}, nil
	}
	return nil, fmt.Errorf("`action` must be open, read or close, got `%s`", action)
}

func browserProgram(browser string) (string, string, error) {
	var tail []string
	var image string
	switch browser {
	case "edge":
		tail, image = []string{"Microsoft", "Edge", "Application", "msedge.exe"}, "msedge.exe"
	case "chrome":
		tail, image = []string{"Google", "Chrome", "Application", "chrome.exe"}, "chrome.exe"
	default:
		return "", "", fmt.Errorf("`browser` must be edge or chrome, got `%s`", browser)
	}
	for _, name := range []string{"ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"} {
		path := os.Getenv(name)
		if path == "" {
			continue
		}
		for _, part := range tail {
			path = join(path, part)
		}
		if isFile(path) {
			return path, image, nil
		}
	}
	return "", "", fmt.Errorf("%s is not installed", browser)
}

// startBrowser holds each part as soon as it exists, so that closeBrowser can undo a start that failed half way.
func startBrowser(product *Product, link *Link, key, browser string, p Params) error {
	program, image, err := browserProgram(browser)
	if err != nil {
		return err
	}
	token := objectToken(product)
	dir, err := objectTempFolder(product, "browser")
	if err != nil {
		return err
	}
	profile := join(dir, "profile")
	info := map[string]any{"image": image, "prof": profile, "token": token}
	object := heldObject{info: info, dir: dir}
	heldObjects[key] = object
	page := join(dir, "page.html")
	if err := os.WriteFile(page, []byte(strings.ReplaceAll(browserPage, "TOKEN", token)), 0o666); err != nil {
		return fmt.Errorf("write %s: %v", page, err)
	}
	url := strings.ReplaceAll("file:///"+strings.ReplaceAll(page, `\`, "/"), " ", "%20")
	private := "--incognito"
	if browser == "edge" {
		private = "--inprivate"
	}
	child, err := link.Start(program, []string{
		"--user-data-dir=" + profile,
		"--no-first-run",
		"--no-default-browser-check",
		"--disable-sync",
		"--new-window",
		"--window-position=100,100",
		"--window-size=900,700",
		private,
		url,
	}, false, "qa-browser")
	if err != nil {
		return err
	}
	object.child = child.ID
	heldObjects[key] = object
	found, err := runScript(link, langPS, browserFindScript, info, p)
	if err != nil {
		return err
	}
	info["hwnds"] = field(found, "hwnds")
	return nil
}

func closeBrowser(link *Link, key string, p Params) (bool, error) {
	object, ok := heldObjects[key]
	if !ok {
		return false, nil
	}
	if object.child != "" {
		if _, err := link.Kill(object.child); err != nil {
			return false, err
		}
		object.child = ""
		heldObjects[key] = object
	}
	// The script stops only the processes whose command line holds this journey's own profile folder.
	if _, err := runScript(link, langPS, browserStopScript, copyInfo(object.info), p); err != nil {
		return false, err
	}
	if object.dir != "" {
		if err := removeMade(object.dir); err != nil {
			return false, err
		}
	}
	delete(heldObjects, key)
	return true, nil
}

func qaBrowser(product *Product, link *Link, p Params) (any, error) {
	if !onWindows {
		return nil, errors.New("`qa_browser` runs only on Windows")
	}
	name, err := ReqStr(p, "name")
	if err != nil {
		return nil, err
	}
	key := "browser:" + name
	action, err := ReqStr(p, "action")
	if err != nil {
		return nil, err
	}
	switch action {
	case "open":
		if err := unopened(key); err != nil {
			return nil, err
		}
		wanted, err := ReqStr(p, "browser")
		if err != nil {
			return nil, err
		}
		if err := startBrowser(product, link, key, wanted, p); err != nil {
			_, cleanup := closeBrowser(link, key, p)
			return nil, withCleanup(err, cleanup)
		}
		object, err := needObject(key)
		return object.info, err
	case "read":
		object, err := needObject(key)
		if err != nil {
			return nil, err
		}
		return runScript(link, langPS, browserReadScript, copyInfo(object.info), p)
	case "close":
		closed, err := closeBrowser(link, key, p)
		if err != nil {
			return nil, err
		}
		return map[string]any{"closed": closed}, nil
	}
	return nil, fmt.Errorf("`action` must be open, read or close, got `%s`", action)
}

func closeFinder(link *Link, info map[string]any, p Params) error {
	_, err := runScript(link, langApple, finderCloseScript, info, p)
	return err
}

func openFinder(link *Link, key string, p Params) (any, error) {
	if err := unopened(key); err != nil {
		return nil, err
	}
	folder, err := ReqStr(p, "folder")
	if err != nil {
		return nil, err
	}
	sub, _ := StrOf(p, "sub")
	path, err := ownedPath(folder, sub)
	if err != nil {
		return nil, err
	}
	root, err := folderRoot(folder)
	if err != nil {
		return nil, err
	}
	info := map[string]any{"path": path, "root": root}
	before, err := runScript(link, langJXA, finderNumbersScript, map[string]any{}, p)
	if err != nil {
		return nil, err
	}
	id, err := runScript(link, langApple, finderOpenScript, info, p)
	if err != nil {
		return nil, err
	}
	info["id"] = id
	number, err := runScript(link, langJXA, finderNewScript, map[string]any{"before": before}, p)
	if err != nil {
		return nil, withCleanup(err, closeFinder(link, info, p))
	}
	info["hwnd"] = number
	heldObjects[key] = heldObject{info: info}
	return info, nil
}

func qaFolderWindow(link *Link, p Params) (any, error) {
	if !onMacOS {
		return nil, errors.New("`qa_folder_window` drives Finder and runs only on macOS")
	}
	name, err := ReqStr(p, "name")
	if err != nil {
		return nil, err
	}
	key := "folder_window:" + name
	action, err := ReqStr(p, "action")
	if err != nil {
		return nil, err
	}
	switch action {
	case "open":
		return openFinder(link, key, p)
	case "read":
		object, err := needObject(key)
		if err != nil {
			return nil, err
		}
		return runScript(link, langJXA, finderReadScript, copyInfo(object.info), p)
	case "navigate":
		object, err := needObject(key)
		if err != nil {
			return nil, err
		}
		args := copyInfo(object.info)
		folder, err := ReqStr(p, "folder")
		if err != nil {
			return nil, err
		}
		sub, _ := StrOf(p, "sub")
		target, err := ownedPath(folder, sub)
		if err != nil {
			return nil, err
		}
		args["path"] = target
		return runScript(link, langJXA, finderNavigateScript, args, p)
	case "close":
		object, ok := heldObjects[key]
		if !ok {
			return map[string]any{"closed": false}, nil
		}
		if err := closeFinder(link, copyInfo(object.info), p); err != nil {
			return nil, err
		}
		delete(heldObjects, key)
		return map[string]any{"closed": true}, nil
	}
	return nil, fmt.Errorf("`action` must be open, read, navigate or close, got `%s`", action)
}

func numberList(value any, count int, key string) ([]float64, error) {
	items, _ := value.([]any)
	out := []float64{}
	for _, item := range items {
		if n, ok := asFloat(item); ok {
			out = append(out, n)
		}
	}
	if len(out) != count {
		return nil, fmt.Errorf("`%s` must be %d numbers", key, count)
	}
	return out, nil
}

func screenPoint(p Params, prefix string) ([]Float, error) {
	if at, ok := p[prefix]; ok {
		n, err := numberList(at, 2, prefix)
		if err != nil {
			return nil, err
		}
		return []Float{Float(math.Round(n[0])), Float(math.Round(n[1]))}, nil
	}
	boxed := prefix + "_box"
	if value, ok := p[boxed]; ok {
		n, err := numberList(value, 4, boxed)
		if err != nil {
			return nil, err
		}
		return []Float{Float(math.Round(n[0] + n[2]/2)), Float(math.Round(n[1] + n[3]/2))}, nil
	}
	return nil, fmt.Errorf("the step needs `%s` or `%s_box`", prefix, prefix)
}

func qaInput(product *Product, link *Link, p Params) (any, error) {
	action, err := ReqStr(p, "action")
	if err != nil {
		return nil, err
	}
	args := map[string]any{"action": action}
	point := func(key, prefix string) error {
		at, err := screenPoint(p, prefix)
		args[key] = at
		return err
	}
	switch {
	case action == "middle_click" && onWindows:
		err = point("from", "at")
	case action == "drag" && onWindows:
		if err = point("from", "from"); err == nil {
			err = point("to", "to")
		}
	case action == "click" && onMacOS:
		err = point("from", "at")
	case action == "key" && onMacOS:
		args["keys"], err = ReqStr(p, "keys")
	default:
		return nil, fmt.Errorf("`qa_input` sends middle_click and drag on Windows, click and key on macOS, not `%s` here",
			action)
	}
	if err != nil {
		return nil, err
	}
	// An empty name would match every window's owner in the script's ownership check.
	if onWindows && product.Process == "" || onMacOS && product.Name == "" {
		return nil, errors.New("`qa_input` needs the app's process name; nothing was sent")
	}
	windows, pids := []uint64{}, []uint64{}
	for _, object := range heldObjects {
		if n, ok := asUint(field(object.info, "hwnd")); ok {
			windows = append(windows, n)
		}
		list, _ := field(object.info, "hwnds").([]any)
		for _, item := range list {
			if n, ok := asUint(item); ok {
				windows = append(windows, n)
			}
		}
		if n, ok := asUint(field(object.info, "pid")); ok {
			pids = append(pids, n)
		}
	}
	args["windows"] = windows
	args["pids"] = pids
	args["idle"] = objectInput.IsZero() || time.Since(objectInput) >= objectOwnInput
	args["app"] = product.Name
	args["process"] = product.Process
	if _, err := runScript(link, objectLang, inputScript, args, p); err != nil {
		return nil, err
	}
	objectInput = time.Now()
	return map[string]any{"sent": action}, nil
}

func qaDialog(link *Link, p Params) (any, error) {
	if !onWindows {
		return nil, errors.New("`qa_dialog` answers the Windows folder chooser only")
	}
	folder, err := ReqStr(p, "folder")
	if err != nil {
		return nil, err
	}
	sub, _ := StrOf(p, "sub")
	target, err := ownedPath(folder, sub)
	if err != nil {
		return nil, err
	}
	hub, err := U64Of(p, "hub_pid")
	if err != nil {
		return nil, err
	}
	if hub == nil {
		return nil, errors.New("the step needs the number `hub_pid`")
	}
	home, err := UserHome()
	if err != nil {
		return nil, err
	}
	rest, ok := strings.CutPrefix(target, filepath.Clean(home))
	if !ok || rest != "" && !os.IsPathSeparator(rest[0]) {
		return nil, errors.New("the chooser is driven only to a folder under the home folder")
	}
	steps := append([]string{}, strings.FieldsFunc(rest, func(r rune) bool { return r == '/' || r == '\\' })...)
	args := map[string]any{"hub": *hub, "home": home, "steps": steps, "path": target}
	return runScript(link, langPS, dialogScript, args, p)
}

// ObjectsStep answers the scratch files, clipboard, windows, browser, input and chooser a journey makes and removes.
// What it makes is held in this process until the step that removes it, so a journey removes its objects in its
// teardown steps: `remove`, `restore` and `close` do nothing for what was never made.
func ObjectsStep(product *Product, link *Link, kind string, p Params) (any, error) {
	switch kind {
	case "qa_files":
		return qaFiles(product, p)
	case "qa_clipboard":
		return qaClipboard(product, link, p)
	case "qa_window":
		return qaWindow(product, link, p)
	case "qa_browser":
		return qaBrowser(product, link, p)
	case "qa_folder_window":
		return qaFolderWindow(link, p)
	case "qa_input":
		return qaInput(product, link, p)
	case "qa_dialog":
		return qaDialog(link, p)
	}
	return nil, fmt.Errorf("%s does not implement `%s`", product.Plugin, kind)
}
