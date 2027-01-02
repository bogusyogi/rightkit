package owner

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/daemon"
)

// Snapshot and restore of the owner's real app data around a journey run (snapshot.rs;
// rightkit#1437, GATE-CONTRACT GC-A10). ArmSnapshot refuses while the app runs, claims one restore
// marker per app before it touches anything, copies every data root into the managed root, hashes
// the copy against the source and proves the source did not change; Armed.Restore puts every root
// back to the manifest exactly, verifies it, and only then removes the marker and the snapshot. A
// kill leaves the marker; the next ArmSnapshot (or rightkit-qa) restores it.
//
// Not ported (ArmSnapshot refuses a config that needs them, and a restore refuses a marker that
// holds them, retaining the marker): the OS credential store ([[snapshot.credentials]]), the
// Credential Manager / Keychain prefix items and web-view roots of app_identifier, an Android
// package, and a credential owner (schema 2).

// SnapshotMarkerFile is the restore marker's file name, one per app under
// <managed root>/snapshots/<app>/.
const SnapshotMarkerFile = "restore-marker.json"

const (
	snapshotsDirName  = "snapshots"
	setAsideDirName   = "set-aside"
	manifestFileName  = "manifest.json"
	rootsDirName      = "roots"
	stateSnapshotting = "snapshotting"
	stateRestoring    = "restoring"
	credProtocol1     = "rightkit.qa.credential-owner/1"
	credProtocol2     = "rightkit.qa.credential-owner/2"
)

// ------------------------------------------------------------------------------------ records

type snapRoot struct {
	Index    int      `json:"index"`
	LivePath string   `json:"livePath"`
	Existed  bool     `json:"existed"`
	File     bool     `json:"file"`
	Exclude  []string `json:"exclude,omitempty"`
}

type snapCred struct {
	Service       string   `json:"service"`
	WindowsTarget *string  `json:"windowsTarget"`
	WindowsPrefix *string  `json:"windowsPrefix"`
	Accounts      []string `json:"accounts"`
}

// snapProgress is the durable schema-2 custody and restore progress (OwnerProgress).
type snapProgress struct {
	SnapshotRequested   bool  `json:"snapshotRequested"`
	CredentialsRestored bool  `json:"credentialsRestored"`
	RootsVerified       []int `json:"rootsVerified"`
	AndroidVerified     bool  `json:"androidVerified"`
	CompletionRequested bool  `json:"completionRequested"`
	Completed           bool  `json:"completed"`
}

func (p snapProgress) empty() bool {
	return !p.SnapshotRequested && !p.CredentialsRestored && len(p.RootsVerified) == 0 && !p.AndroidVerified && !p.CompletionRequested && !p.Completed
}

// snapMarker is snapshot.rs Marker: the restore marker, with every field the Rust marker has so
// a marker survives a Go rewrite unchanged.
type snapMarker struct {
	Schema             uint32          `json:"schema"`
	SnapshotID         string          `json:"snapshotId"`
	App                string          `json:"app"`
	State              string          `json:"state"`
	OwnerPid           uint32          `json:"ownerPid"`
	OwnerCommand       *string         `json:"ownerCommand"`
	CreatedAt          string          `json:"createdAt"`
	SnapshotDir        string          `json:"snapshotDir"`
	Roots              []snapRoot      `json:"roots"`
	Credentials        []snapCred      `json:"credentials"`
	ManifestSha256     *string         `json:"manifestSha256"`
	CredentialsSha256  *string         `json:"credentialsSha256"`
	CredentialOwner    json.RawMessage `json:"credentialOwner,omitempty"`
	CredentialProtocol string          `json:"credentialProtocol"`
	OwnerProgress      snapProgress    `json:"ownerProgress"`
	ProcessNames       []string        `json:"processNames"`
	Android            json.RawMessage `json:"android"`
	CredmanPrefix      *string         `json:"credmanPrefix,omitempty"`
	CredmanSha256      *string         `json:"credmanSha256,omitempty"`
	KeychainPrefix     *string         `json:"keychainPrefix,omitempty"`
	WebviewIdentifier  *string         `json:"webviewIdentifier,omitempty"`
	KeychainSha256     *string         `json:"keychainSha256,omitempty"`
	// Started is false from arming until a scenario or a launch begins (snapMarkStarted). A marker
	// without it, from rightkit-qa or an older run, says nothing about that.
	Started *bool `json:"started,omitempty"`
}

type snapManifest struct {
	Roots   map[string][]snapEntry `json:"roots"`
	Android json.RawMessage        `json:"android,omitempty"`
}

func (m *snapMarker) normalize() {
	if m.Roots == nil {
		m.Roots = []snapRoot{}
	}
	if m.Credentials == nil {
		m.Credentials = []snapCred{}
	}
	if m.ProcessNames == nil {
		m.ProcessNames = []string{}
	}
	if m.OwnerProgress.RootsVerified == nil {
		m.OwnerProgress.RootsVerified = []int{}
	}
	if m.CredentialProtocol == "" {
		m.CredentialProtocol = credProtocol1
	}
}

// armed is the part of the marker the launch guards read.
func (m snapMarker) armed() armedMarker {
	schema, pid, dir := m.Schema, m.OwnerPid, m.SnapshotDir
	out := armedMarker{Schema: &schema, State: m.State, OwnerPid: &pid, OwnerCommand: m.OwnerCommand, SnapshotDir: &dir}
	for _, r := range m.Roots {
		idx, live := uint64(r.Index), r.LivePath
		out.Roots = append(out.Roots, markerRoot{Index: &idx, LivePath: &live, Exclude: r.Exclude})
	}
	return out
}

// ------------------------------------------------------------------- marker custody validation

func rawPresent(obj map[string]json.RawMessage, key string) bool {
	v, ok := obj[key]
	return ok && strings.TrimSpace(string(v)) != "null"
}

// rawSet says an optional JSON field is present and not null.
func rawSet(raw json.RawMessage) bool {
	return len(raw) > 0 && strings.TrimSpace(string(raw)) != "null"
}

// singleComponent is single_component: one normal path component.
func singleComponent(v string) bool {
	return v != "" && v != "." && v != ".." && filepath.IsLocal(v) && filepath.Base(v) == v && !strings.ContainsAny(v, `/\`)
}

// validateCustody is coordinator::validate: a schema-1 marker carries no schema-2 progress, and a
// schema-2 marker's custody and restore progress are consistent.
func validateCustody(m *snapMarker) error {
	p := m.OwnerProgress
	if m.CredentialProtocol != credProtocol2 {
		if !p.empty() {
			return errf("schema-1 marker contains schema-2 progress; marker retained")
		}
		return nil
	}
	hasRoot := func(i int) bool {
		for _, r := range m.Roots {
			if r.Index == i {
				return true
			}
		}
		return false
	}
	verified := func(i int) bool {
		for _, v := range p.RootsVerified {
			if v == i {
				return true
			}
		}
		return false
	}
	hasAndroid := rawSet(m.Android)
	restoresVerified := p.CredentialsRestored && (!hasAndroid || p.AndroidVerified)
	for _, r := range m.Roots {
		restoresVerified = restoresVerified && verified(r.Index)
	}
	bad := !singleComponent(m.App) || !singleComponent(m.SnapshotID) || !filepath.IsAbs(m.SnapshotDir) || hasDotElement(m.SnapshotDir) ||
		!rawSet(m.CredentialOwner) || len(m.Credentials) == 0 ||
		(m.CredentialsSha256 != nil && !p.SnapshotRequested) ||
		((p.CredentialsRestored || len(p.RootsVerified) > 0 || p.AndroidVerified) && (m.CredentialsSha256 == nil || m.State != stateRestoring)) ||
		(p.AndroidVerified && !hasAndroid) ||
		(p.CompletionRequested && (!restoresVerified || m.State != stateRestoring)) ||
		(p.Completed && !p.CompletionRequested)
	for _, i := range p.RootsVerified {
		bad = bad || !hasRoot(i)
	}
	if bad {
		return errf("schema-2 marker has inconsistent custody/restore progress; marker retained")
	}
	return nil
}

func hasDotElement(p string) bool {
	for _, part := range strings.FieldsFunc(p, func(r rune) bool { return r == '/' || r == filepath.Separator }) {
		if part == ".." || part == "." {
			return true
		}
	}
	return false
}

var progressKeys = []string{"snapshotRequested", "credentialsRestored", "rootsVerified", "androidVerified", "completionRequested", "completed"}

// parseSnapMarker is read_marker: the marker must be a complete, well-typed restore marker of
// schema 1 whose custody progress validates. A missing or null required field, an unknown
// ownerProgress field or another schema refuses it.
func parseSnapMarker(path string, data []byte) (snapMarker, error) {
	bad := func(why string) (snapMarker, error) {
		return snapMarker{}, errf("restore marker %s is unreadable: %s", path, why)
	}
	var top map[string]json.RawMessage
	if err := json.Unmarshal(data, &top); err != nil || top == nil {
		if err == nil {
			err = errf("not a JSON object")
		}
		return bad(err.Error())
	}
	for _, k := range []string{"schema", "snapshotId", "app", "state", "ownerPid", "createdAt", "snapshotDir", "roots", "credentials"} {
		if !rawPresent(top, k) {
			return bad("missing field `" + k + "`")
		}
	}
	for _, k := range []string{"processNames", "credentialProtocol", "ownerProgress"} {
		if v, ok := top[k]; ok && strings.TrimSpace(string(v)) == "null" {
			return bad("`" + k + "` must not be null")
		}
	}
	var m snapMarker
	if err := json.Unmarshal(data, &m); err != nil {
		return bad(err.Error())
	}
	var roots []map[string]json.RawMessage
	_ = json.Unmarshal(top["roots"], &roots)
	for _, r := range roots {
		for _, k := range []string{"index", "livePath", "existed"} {
			if !rawPresent(r, k) {
				return bad("a root lacks `" + k + "`")
			}
		}
		if v, ok := r["file"]; ok && strings.TrimSpace(string(v)) == "null" {
			return bad("a root's `file` must not be null")
		}
	}
	var creds []map[string]json.RawMessage
	_ = json.Unmarshal(top["credentials"], &creds)
	for _, c := range creds {
		for _, k := range []string{"service", "accounts"} {
			if !rawPresent(c, k) {
				return bad("a credential set lacks `" + k + "`")
			}
		}
	}
	if raw, ok := top["ownerProgress"]; ok {
		var obj map[string]json.RawMessage
		if err := json.Unmarshal(raw, &obj); err != nil || obj == nil {
			return bad("`ownerProgress` is not an object")
		}
		for k := range obj {
			known := false
			for _, want := range progressKeys {
				known = known || k == want
			}
			if !known {
				return bad("`ownerProgress` has an unknown field `" + k + "`")
			}
		}
		for _, k := range progressKeys {
			if !rawPresent(obj, k) {
				return bad("`ownerProgress` lacks `" + k + "`")
			}
		}
	}
	if m.CredentialProtocol != "" && m.CredentialProtocol != credProtocol1 && m.CredentialProtocol != credProtocol2 {
		return bad("unknown credentialProtocol " + strconv.Quote(m.CredentialProtocol))
	}
	m.normalize()
	if m.Schema != markerSchema {
		return snapMarker{}, errf("restore marker %s has schema %d, this rightkit-qa reads %d", path, m.Schema, markerSchema)
	}
	if err := validateCustody(&m); err != nil {
		return snapMarker{}, err
	}
	return m, nil
}

func readSnapMarker(path string) (snapMarker, error) {
	b, err := os.ReadFile(path)
	if err != nil {
		return snapMarker{}, errf("cannot read %s: %v", path, err)
	}
	return parseSnapMarker(path, b)
}

// snapUnsupported names what a marker holds that the Go restore cannot put back.
func snapUnsupported(m *snapMarker) string {
	switch {
	case m.CredentialProtocol == credProtocol2 || rawSet(m.CredentialOwner):
		return "a credential owner (schema 2)"
	case len(m.Credentials) > 0:
		return "OS credential store items"
	case rawSet(m.Android):
		return "an Android package"
	case m.CredmanPrefix != nil || m.KeychainPrefix != nil || m.WebviewIdentifier != nil:
		return "app_identifier credential and web-view data"
	}
	return ""
}

// ------------------------------------------------------------------------------------ environment

// snapEnv is what the engine reads from the machine, so tests supply fakes.
type snapEnv struct {
	running     func([]string) ([]string, error)
	folders     func() (snapFolders, error)
	suiteShared func() (string, error)
	pid         uint32
	fingerprint func(uint32) (string, bool)
	alive       func(uint32) bool
	// quietWait is how long arming waits for a named process to exit on its own; stoppedWait how
	// long a restore waits for the app and its helpers to leave; poll is the interval.
	quietWait, stoppedWait, poll time.Duration
	logf                         func(format string, args ...any)
}

func defaultSnapEnv() snapEnv {
	return snapEnv{
		running: RunningProcesses,
		folders: snapAccountFolders,
		suiteShared: func() (string, error) {
			s, err := daemon.PerUserDefault()
			if err != nil {
				return "", err
			}
			return s.Root(), nil
		},
		pid:         uint32(os.Getpid()),
		fingerprint: processFingerprint,
		alive:       processAlive,
		quietWait:   10 * time.Second,
		stoppedWait: 15 * time.Second,
		poll:        250 * time.Millisecond,
		logf:        func(format string, args ...any) { fmt.Fprintf(os.Stderr, format+"\n", args...) },
	}
}

// snapManagedRoot is storage::managed_root(None): RIGHTKIT_MANAGED_ROOT, else the workstation
// default when its drive exists, else the runner's temp dir, then the system temp dir.
func snapManagedRoot() string {
	if v := os.Getenv("RIGHTKIT_MANAGED_ROOT"); strings.TrimSpace(v) != "" {
		return v
	}
	workstation, volume := "/Volumes/D/.rightkit-managed", "/Volumes/D"
	if runtime.GOOS == "windows" {
		workstation, volume = `D:\.rightkit-managed`, `D:\`
	}
	if fi, err := os.Stat(volume); err == nil && fi.IsDir() {
		return workstation
	}
	temp := os.TempDir()
	if r := os.Getenv("RUNNER_TEMP"); r != "" {
		if fi, err := os.Stat(r); err == nil && fi.IsDir() {
			temp = r
		}
	}
	return filepath.Join(temp, "rightkit-managed")
}

// ------------------------------------------------------------------------------------ marker files

func snapMarshalMarker(m *snapMarker) ([]byte, error) {
	m.normalize()
	b, err := json.MarshalIndent(m, "", "  ")
	if err != nil {
		return nil, errf("cannot encode the restore marker: %v", err)
	}
	return b, nil
}

// snapWriteMarker replaces the marker atomically (a temp file, then a rename), so a crash never
// leaves no marker.
func snapWriteMarker(path string, m *snapMarker) error {
	b, err := snapMarshalMarker(m)
	if err != nil {
		return err
	}
	tmp := path + ".tmp"
	if err := writePrivateFile(tmp, b); err != nil {
		return errf("cannot write restore marker %s: %v", path, err)
	}
	if err := os.Rename(tmp, path); err != nil {
		_ = os.Remove(tmp)
		return errf("cannot write restore marker %s: %v", path, err)
	}
	return nil
}

// snapClaimMarker exclusively creates the marker (an existing one must be recovered first).
func snapClaimMarker(path string, m *snapMarker) error {
	b, err := snapMarshalMarker(m)
	if err != nil {
		return err
	}
	f, err := snapCreatePrivateNew(path)
	if err != nil {
		return errf("cannot claim restore marker %s (an existing marker must be recovered first): %v", path, err)
	}
	if _, err := f.Write(b); err != nil {
		_ = f.Close()
		_ = os.Remove(path)
		return errf("cannot write %s: %v", path, err)
	}
	if err := f.Sync(); err != nil {
		_ = f.Close()
		_ = os.Remove(path)
		return errf("cannot sync %s: %v", path, err)
	}
	if err := f.Close(); err != nil {
		_ = os.Remove(path)
		return errf("cannot write %s: %v", path, err)
	}
	return nil
}

// snapEnsurePrivateDir is rightkit_fs::private::ensure_private_dir: create the directory and any
// missing ancestors (each new one owner-only), refuse a link or a file at the leaf.
func snapEnsurePrivateDir(dir string) error {
	if dir == "" {
		return errf("cannot create %s: empty path", dir)
	}
	var missing []string
	for p := dir; ; {
		if _, err := os.Lstat(p); err == nil {
			break
		} else if !os.IsNotExist(err) {
			return errf("cannot create %s: %v", p, err)
		}
		missing = append(missing, p)
		parent := filepath.Dir(p)
		if parent == p {
			break
		}
		p = parent
	}
	for i := len(missing) - 1; i >= 0; i-- {
		if err := snapMkdirPrivate(missing[i]); err != nil {
			return errf("cannot create %s: %v", missing[i], err)
		}
	}
	fi, err := os.Lstat(dir)
	if err != nil {
		return errf("cannot create %s: %v", dir, err)
	}
	if fi.Mode()&os.ModeSymlink != 0 {
		return errf("cannot create %s: it is a symbolic link", dir)
	}
	if !fi.IsDir() {
		return errf("cannot create %s: it is not a directory", dir)
	}
	if err := snapRestrictDir(dir); err != nil {
		return errf("cannot restrict %s: %v", dir, err)
	}
	return nil
}

func snapDiscard(markerPath, snapDir string) {
	if _, err := os.Lstat(snapDir); err == nil {
		_ = snapRemoveTree(snapDir)
	}
	_ = os.Remove(markerPath)
}

// snapManagedOf is the managed root of a marker path <managed>/snapshots/<app>/restore-marker.json.
func snapManagedOf(markerPath string) (string, error) {
	snaps := filepath.Dir(filepath.Dir(markerPath))
	managed := filepath.Dir(snaps)
	if pathFold(filepath.Base(snaps)) != snapshotsDirName || managed == snaps || managed == "." {
		return "", errf("%s is not under a managed root", markerPath)
	}
	return managed, nil
}

func snapEnsureStopped(env snapEnv, m *snapMarker) error {
	if blankAll(m.ProcessNames) {
		return nil
	}
	running, err := env.running(m.ProcessNames)
	if err != nil {
		return err
	}
	if len(running) > 0 {
		return errf("snapshot refuses while configured app/helper processes run (%s); marker retained", strings.Join(running, ", "))
	}
	return nil
}

// snapEnsureStoppedBeforeRestore waits a bounded time for the run's own app and helpers to leave;
// it never stops a process.
func snapEnsureStoppedBeforeRestore(env snapEnv, m *snapMarker) error {
	deadline := time.Now().Add(env.stoppedWait)
	for {
		err := snapEnsureStopped(env, m)
		if err == nil || !time.Now().Before(deadline) {
			return err
		}
		time.Sleep(env.poll)
	}
}

// -------------------------------------------------------------------------------------------- arm

// RestoreReport is what a restore (or a recovery) did.
type RestoreReport struct {
	App            string
	SnapshotID     string
	RootsRestored  int
	ManifestSHA256 string
	// Discarded: the marker read `snapshotting`, nothing live had been changed, the half-built
	// snapshot was removed.
	Discarded bool
	// SetAside is where the snapshot of a run that never started was moved; live data was not
	// touched.
	SetAside string
}

// Describe is RestoreReport::describe.
func (r RestoreReport) Describe() string {
	if r.Discarded {
		return "snapshot " + r.SnapshotID + " of " + r.App + ": discarded an unfinished snapshot, live data was never touched"
	}
	if r.SetAside != "" {
		return "snapshot " + r.SnapshotID + " of " + r.App + ": its run never started the app, so live data was not touched; the copy was moved to " + r.SetAside
	}
	return "snapshot " + r.SnapshotID + " of " + r.App + ": restored " + strconv.Itoa(r.RootsRestored) + " data folder(s), 0 credential item(s), verified against the manifest"
}

// Armed is a snapshot taken and verified; the data it covers is restored by Restore or, if that
// never runs, by the next ArmSnapshot (or rightkit-qa) start.
type Armed struct {
	env        snapEnv
	markerPath string
	marker     snapMarker
	mu         sync.Mutex
	done       bool
	report     RestoreReport
	err        error
}

// MarkerPath is the exact restore marker this snapshot holds, for a child process
// (MarkerEnv).
func (a *Armed) MarkerPath() string { return a.markerPath }

// SnapshotID is the id of the snapshot.
func (a *Armed) SnapshotID() string { return a.marker.SnapshotID }

// Restore puts every data folder back to the snapshot, verifies it against the manifest, then
// removes the marker and the snapshot. On an error the marker stays and the next start tries
// again. It runs once; a second call returns the first call's result.
func (a *Armed) Restore() (RestoreReport, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.done {
		return a.report, a.err
	}
	a.done = true
	unregisterArmedMarker(a.markerPath)
	a.report, a.err = restoreSnapMarker(a.env, a.markerPath, &a.marker)
	return a.report, a.err
}

// errOwnerData is every refusal to touch the owner's data, given before anything is looked up on the disk.
var errOwnerData = errf("QA may not read, list or copy the owner's data. Run the app's private dev entry on its own folder through rightctl with Isolation. Nothing was read.")

// ArmSnapshot refuses: a snapshot is a copy of the owner's data. Recovery of one taken earlier still works.
func ArmSnapshot(string, SnapshotConfig, string) (*Armed, error) { return nil, errOwnerData }

func snapCfgUnsupported(cfg SnapshotConfig) string {
	switch {
	case cfg.CredentialOwnerRequired:
		return "a credential owner"
	case len(cfg.Credentials) > 0:
		return "[[snapshot.credentials]]"
	case cfg.AppIdentifier != "":
		return "app_identifier"
	case cfg.HasAndroid:
		return "[snapshot.android]"
	}
	return ""
}

func armSnapshot(env snapEnv, app string, cfg SnapshotConfig, managed string) (*Armed, error) {
	if err := cfg.Validate(); err != nil {
		return nil, err
	}
	if what := snapCfgUnsupported(cfg); what != "" {
		return nil, errf("this snapshot needs %s, which the Go snapshot does not cover (it reads no OS credential store, web-view data or Android package); arm it through rightkit-qa and pass its marker in %s. Nothing was changed.", what, MarkerEnv)
	}
	if !singleComponent(app) {
		return nil, errf("snapshot app must be one normal path component")
	}
	if abs, err := filepath.Abs(managed); err == nil {
		managed = abs
	}
	notes, err := recoverSnapAll(env, managed)
	for _, n := range notes {
		env.logf("[qa] %s", n)
	}
	if err != nil {
		return nil, err
	}
	var running []string
	if !blankAll(cfg.ProcessNames) {
		deadline := time.Now().Add(env.quietWait)
		for {
			running, err = env.running(cfg.ProcessNames)
			if err != nil {
				return nil, err
			}
			if len(running) == 0 || !time.Now().Before(deadline) {
				break
			}
			time.Sleep(env.poll)
		}
	}
	if len(running) > 0 {
		return nil, errf("%s is running (%s); quit it before a journey run. Nothing was changed.", app, strings.Join(running, ", "))
	}
	roots, err := resolveSnapRoots(env, cfg, managed)
	if err != nil {
		return nil, err
	}
	excludes, err := resolveSnapExcludes(env, cfg, roots)
	if err != nil {
		return nil, err
	}
	appDir := filepath.Join(managed, snapshotsDirName, app)
	if err := snapEnsurePrivateDir(appDir); err != nil {
		return nil, err
	}
	id := newUUID()
	snapDir := filepath.Join(appDir, id)
	markerPath := filepath.Join(appDir, SnapshotMarkerFile)
	var records []snapRoot
	for i, r := range roots {
		existed := false
		if fi, err := os.Stat(r.path); err == nil {
			if r.file {
				existed = fi.Mode().IsRegular()
			} else {
				existed = fi.IsDir()
			}
		}
		records = append(records, snapRoot{Index: i, LivePath: r.path, Existed: existed, File: r.file, Exclude: excludes[i]})
	}
	marker := snapMarker{
		Schema: markerSchema, SnapshotID: id, App: app, State: stateSnapshotting, OwnerPid: env.pid,
		CreatedAt: nowISO(), SnapshotDir: snapDir, Roots: records, CredentialProtocol: credProtocol1,
		ProcessNames: append([]string(nil), cfg.ProcessNames...),
	}
	if fp, ok := env.fingerprint(env.pid); ok {
		marker.OwnerCommand = &fp
	}
	// The marker comes first: nothing is copied before it exists.
	if err := snapClaimMarker(markerPath, &marker); err != nil {
		return nil, err
	}
	manifestSha, err := snapBuild(markerPath, snapDir, &marker)
	if err == nil {
		err = snapEnsureStopped(env, &marker)
		if err != nil {
			snapDiscard(markerPath, snapDir)
			return nil, errf("snapshot failed before launch: %v", err)
		}
		marker.ManifestSha256 = &manifestSha
		marker.State = stateArmed
		marker.Started = new(bool)
		if werr := snapWriteMarker(markerPath, &marker); werr != nil {
			snapDiscard(markerPath, snapDir)
			return nil, werr
		}
		RegisterArmedMarker(markerPath)
		return &Armed{env: env, markerPath: markerPath, marker: marker}, nil
	}
	// Live data was only read: removing the snapshot's own files is safe.
	snapDiscard(markerPath, snapDir)
	return nil, errf("snapshot failed before launch: %v", err)
}

// snapMarkStarted records in the armed marker of this run that the app's data may change from now
// on. Without that a recovery sets the snapshot aside instead of restoring it.
func snapMarkStarted() error {
	path := ArmedMarkerPath()
	if path == "" {
		path = os.Getenv(MarkerEnv)
	}
	if path == "" {
		return nil
	}
	m, err := readSnapMarker(path)
	if err != nil {
		return err
	}
	if m.Started == nil || *m.Started {
		return nil
	}
	*m.Started = true
	return snapWriteMarker(path, &m)
}

// snapSetAside moves the marker and the snapshot of a run that never started out of the folder
// recovery reads. The app may have been used since, so its live data is newer than the copy; the
// copy is the owner's data, so it is kept.
func snapSetAside(markerPath string, m *snapMarker) (RestoreReport, error) {
	report := RestoreReport{App: m.App, SnapshotID: m.SnapshotID}
	managed, err := snapManagedOf(markerPath)
	if err != nil {
		return report, err
	}
	if !singleComponent(m.App) || !singleComponent(m.SnapshotID) || !samePath(m.SnapshotDir, filepath.Join(filepath.Dir(markerPath), m.SnapshotID)) {
		return report, errf("the restore marker's snapshot directory differs from its location; marker retained, live data was NOT touched")
	}
	parent := filepath.Join(managed, setAsideDirName)
	if err := snapEnsurePrivateDir(parent); err != nil {
		return report, err
	}
	target := filepath.Join(parent, m.App+"-"+m.SnapshotID)
	if err := os.Rename(m.SnapshotDir, target); err != nil {
		return report, errf("cannot set the snapshot aside: %v; live data was NOT touched", err)
	}
	if err := os.Rename(markerPath, filepath.Join(target, SnapshotMarkerFile)); err != nil {
		return report, errf("cannot set %s aside: %v; live data was NOT touched", markerPath, err)
	}
	report.SetAside = target
	return report, nil
}

func unregisterArmedMarker(markerPath string) {
	armedMu.Lock()
	defer armedMu.Unlock()
	kept := armedMarkers[:0]
	for _, p := range armedMarkers {
		if p != markerPath {
			kept = append(kept, p)
		}
	}
	armedMarkers = kept
}

// snapBuild is build_snapshot (schema 1, no credentials): copy every root, prove the copy equals
// the source and the source did not move, write the manifest and bind its hash into the marker.
func snapBuild(markerPath, snapDir string, m *snapMarker) (string, error) {
	if err := snapEnsurePrivateDir(snapDir); err != nil {
		return "", err
	}
	manifest := snapManifest{Roots: map[string][]snapEntry{}}
	// SSOT 1.4 O3: the app's content store sits beside its snapshots, kept between runs.
	store := filepath.Join(filepath.Dir(snapDir), snapStoreDir)
	kept := map[string]bool{}
	for _, r := range m.Roots {
		live := r.LivePath
		entries := []snapEntry{}
		dst := filepath.Join(snapDir, rootsDirName, strconv.Itoa(r.Index))
		switch {
		case r.Existed && r.File:
			entry, err := snapFileEntry(live)
			if err != nil {
				return "", err
			}
			if err := os.MkdirAll(dst, 0o755); err != nil {
				return "", errf("cannot create %s: %v", dst, err)
			}
			if err := snapCopyFile(live, snapRelPath(dst, entry.Rel)); err != nil {
				return "", err
			}
			entries = []snapEntry{entry}
			copied, err := snapScan(dst, nil)
			if err != nil {
				return "", err
			}
			if bad := snapDiff(entries, copied, false); len(bad) > 0 {
				return "", errf("the copy of %s does not match its source: %s", live, strings.Join(bad, "; "))
			}
			again, err := snapFileEntry(live)
			if err != nil {
				return "", err
			}
			if moved := snapDiff(entries, []snapEntry{again}, true); len(moved) > 0 {
				return "", errf("%s changed while it was copied: %s", live, strings.Join(moved, "; "))
			}
		case r.Existed:
			var err error
			entries, err = snapScan(live, r.Exclude)
			if err != nil {
				return "", err
			}
			if err := snapCopyTree(live, dst, entries, store); err != nil {
				return "", err
			}
			for _, e := range entries {
				if e.Kind == "file" && e.Sha256 != nil {
					kept[snapStoreKey(*e.Sha256, e.Mode)] = true
				}
			}
			copied, err := snapScan(dst, nil)
			if err != nil {
				return "", err
			}
			if bad := snapDiff(entries, copied, false); len(bad) > 0 {
				// A store entry whose bytes are not its name would fail every run: drop the store so
				// the next run fills it again from the live data, and fail this one.
				_ = snapRemoveTree(store)
				return "", errf("the copy of %s does not match its source: %s", live, strings.Join(bad, "; "))
			}
			// The source must not have changed while it was copied.
			again, err := snapScan(live, r.Exclude)
			if err != nil {
				return "", err
			}
			if moved := snapDiff(entries, again, true); len(moved) > 0 {
				return "", errf("%s changed while it was copied (is the app still writing?): %s", live, strings.Join(moved, "; "))
			}
		}
		manifest.Roots[strconv.Itoa(r.Index)] = entries
	}
	snapPruneStore(store, kept)
	b, err := json.MarshalIndent(manifest, "", "  ")
	if err != nil {
		return "", errf("cannot encode the manifest: %v", err)
	}
	path := filepath.Join(snapDir, manifestFileName)
	if err := writePrivateFile(path, b); err != nil {
		return "", errf("cannot write %s: %v", path, err)
	}
	sha := sha256Hex(b)
	m.ManifestSha256 = &sha
	if err := snapWriteMarker(markerPath, m); err != nil {
		return "", err
	}
	return sha, nil
}

// -------------------------------------------------------------------------- restore and recover

func snapMarkerOwnerAlive(env snapEnv, m *snapMarker) bool {
	return markerOwnerAlive(m.armed(), env.pid, env.alive, env.fingerprint)
}

// restoreSnapMarker is restore_marker for a schema-1 marker with directory roots only: it checks
// everything it will rely on before the first live write, restores each root, verifies it against
// the manifest, and only then removes the marker and the snapshot. Anything it cannot put back
// (see the file comment) is refused with the marker retained and live data untouched.
func restoreSnapMarker(env snapEnv, markerPath string, m *snapMarker) (RestoreReport, error) {
	report := RestoreReport{App: m.App, SnapshotID: m.SnapshotID}
	managed, err := snapManagedOf(markerPath)
	if err != nil {
		return report, err
	}
	if what := snapUnsupported(m); what != "" {
		return report, errf("this restore marker holds %s, which the Go snapshot cannot put back; marker retained, live data was NOT touched. Recover it with rightkit-qa", what)
	}
	if err := validateCustody(m); err != nil {
		return report, err
	}
	snapDir := m.SnapshotDir
	appDir := filepath.Join(managed, snapshotsDirName, m.App)
	if !singleComponent(m.App) || !singleComponent(m.SnapshotID) ||
		!samePath(filepath.Dir(markerPath), appDir) || !samePath(snapDir, filepath.Join(appDir, m.SnapshotID)) {
		return report, errf("the restore marker's snapshot directory differs from its location; marker retained, live data was NOT touched")
	}
	if err := snapEnsureStoppedBeforeRestore(env, m); err != nil {
		return report, err
	}
	if m.State == stateSnapshotting {
		// Live data was only read.
		snapDiscard(markerPath, snapDir)
		report.Discarded = true
		return report, nil
	}
	if m.State != stateArmed && m.State != stateRestoring {
		return report, errf("restore marker has the unknown state %q", m.State)
	}
	if m.ManifestSha256 != nil {
		report.ManifestSHA256 = *m.ManifestSha256
	}
	// Before the first live write: the snapshot must be the one the marker describes.
	manifestPath := filepath.Join(snapDir, manifestFileName)
	manifestBytes, err := os.ReadFile(manifestPath)
	if err != nil {
		return report, errf("cannot read %s: %v", manifestPath, err)
	}
	if m.ManifestSha256 == nil || sha256Hex(manifestBytes) != *m.ManifestSha256 {
		return report, errf("the snapshot manifest does not match the restore marker; live data was NOT touched")
	}
	var manifest snapManifest
	if err := json.Unmarshal(manifestBytes, &manifest); err != nil {
		return report, errf("the snapshot manifest is unreadable: %v; live data was NOT touched", err)
	}
	if len(manifest.Roots) != len(m.Roots) {
		return report, errf("snapshot manifest root count differs from the marker")
	}
	seen := map[int]bool{}
	for _, r := range m.Roots {
		if seen[r.Index] {
			return report, errf("snapshot marker contains duplicate root indices")
		}
		seen[r.Index] = true
	}
	for _, entries := range manifest.Roots {
		rels := map[string]bool{}
		for _, e := range entries {
			badRel := e.Rel == "" || filepath.IsAbs(e.Rel) || strings.HasPrefix(e.Rel, "/") || hasDotElement(e.Rel) || rels[e.Rel]
			if runtime.GOOS == "windows" && strings.Contains(e.Rel, `\`) {
				badRel = true
			}
			if badRel {
				return report, errf("snapshot manifest contains an unsafe or duplicate relative path")
			}
			rels[e.Rel] = true
		}
	}
	home := ""
	if f, err := env.folders(); err == nil {
		home = f.Home
	}
	for _, r := range m.Roots {
		if err := checkRootSane(r.LivePath, managed, r.File, home); err != nil {
			return report, err
		}
		entries, ok := manifest.Roots[strconv.Itoa(r.Index)]
		if !ok {
			return report, errf("the snapshot manifest lacks a data folder the marker names; live data was NOT touched")
		}
		if r.Existed {
			copyDir := filepath.Join(snapDir, rootsDirName, strconv.Itoa(r.Index))
			copied, err := snapScan(copyDir, nil)
			if err != nil {
				return report, err
			}
			if bad := snapDiff(entries, copied, false); len(bad) > 0 {
				return report, errf("the snapshot copy of %s is damaged (%s); live data was NOT touched", r.LivePath, strings.Join(bad, "; "))
			}
		}
	}
	if err := snapEnsureStoppedBeforeRestore(env, m); err != nil {
		return report, err
	}
	m.State = stateRestoring
	if err := snapWriteMarker(markerPath, m); err != nil {
		return report, err
	}
	for _, r := range m.Roots {
		entries := manifest.Roots[strconv.Itoa(r.Index)]
		snapRootDir := filepath.Join(snapDir, rootsDirName, strconv.Itoa(r.Index))
		if r.File {
			err = snapRestoreFileRoot(r.LivePath, snapRootDir, r.Existed, entries)
		} else {
			err = snapRestoreRoot(r.LivePath, snapRootDir, r.Existed, entries, r.Exclude)
		}
		if err != nil {
			return report, err
		}
		report.RootsRestored++
	}
	// Everything is verified: the marker goes first, then the snapshot.
	if err := os.Remove(markerPath); err != nil {
		return report, errf("cannot remove %s: %v", markerPath, err)
	}
	_ = snapRemoveTree(snapDir)
	return report, nil
}

// recoverSnapAll is recover_all: restore (or discard) every leftover marker whose owner process is
// gone. A marker whose owner is still alive is left alone and reported. An error means a snapshot
// could not be restored: stop.
func recoverSnapAll(env snapEnv, managed string) ([]string, error) {
	dir := filepath.Join(managed, snapshotsDirName)
	var notes []string
	fi, err := os.Stat(dir)
	if err != nil || !fi.IsDir() {
		return notes, nil
	}
	items, err := os.ReadDir(dir)
	if err != nil {
		return notes, errf("cannot read %s: %v", dir, err)
	}
	for _, item := range items {
		markerPath := filepath.Join(dir, item.Name(), SnapshotMarkerFile)
		if mi, err := os.Stat(markerPath); err != nil || !mi.Mode().IsRegular() {
			continue
		}
		m, err := readSnapMarker(markerPath)
		if err != nil {
			return notes, err
		}
		if snapMarkerOwnerAlive(env, &m) {
			notes = append(notes, "snapshot "+m.SnapshotID+" of "+m.App+" is held by the running process "+strconv.FormatUint(uint64(m.OwnerPid), 10)+"; left alone")
			continue
		}
		settle := func() (RestoreReport, error) { return restoreSnapMarker(env, markerPath, &m) }
		if m.State == stateArmed && m.Started != nil && !*m.Started {
			settle = func() (RestoreReport, error) { return snapSetAside(markerPath, &m) }
		}
		report, err := settle()
		if err != nil {
			return notes, errf("crash recovery of snapshot %s of %s FAILED: %v. The marker %s stays; fix the cause and start again. Nothing else will run.", m.SnapshotID, m.App, err, markerPath)
		}
		notes = append(notes, "crash recovery: "+report.Describe())
	}
	return notes, nil
}
