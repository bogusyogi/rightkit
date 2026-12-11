package spec

import (
	"strings"
	"testing"
)

const valid = `{
  "schema": 1, "rightkit": "1.0.0", "app": "rightapp", "visibility": "public",
  "ci": {"systems": ["windows", "macos"]},
  "env": ["VITE_API_BASE"],
  "node": {"reads": ["src", "tsconfig.json", "package.json", "pnpm-lock.yaml"]},
  "workspaces": [
    {"id": "app", "kind": "tauri", "reads": ["Cargo.toml", "Cargo.lock", "crates", "src-tauri", "src", "package.json", "pnpm-lock.yaml"],
     "frontend": {"reads": ["src", "index.html", "vite.config.ts"]}, "sidecars": ["rightapp-engine"],
     "package": {"artifacts": {"windows": ["release/bundle/nsis/*.exe"], "macos": ["release/bundle/dmg/*.dmg"]}}},
    {"id": "tools", "kind": "rust", "dir": "tools", "reads": ["tools", "crates/protocol"], "one_pass": false, "lib": false}
  ],
  "release": {"version": {"file": "src-tauri/tauri.conf.json", "pointer": "/version"}, "publish": {"kind": "gh-release"}}
}`

func TestAWellFormedFileIsRead(t *testing.T) {
	s, err := Parse([]byte(valid))
	if err != nil {
		t.Fatal(err)
	}
	app, tools := s.Workspace("app"), s.Workspace("tools")
	if !app.OnePassOn() || !app.HasLib() || app.TauriFolder() != "src-tauri" || app.Folder() != "." {
		t.Fatalf("a tauri workspace's defaults: %+v", app)
	}
	if tools.OnePassOn() || tools.HasLib() || tools.Manifest != "" || tools.Folder() != "tools" {
		t.Fatalf("what a workspace says wins over the defaults: %+v", tools)
	}
}

// Each change makes the file one the generator must refuse, and the refusal says why.
func TestEveryMalformedFileIsRefusedWithItsReason(t *testing.T) {
	for name, c := range map[string]struct{ from, to, want string }{
		"the whole repository as reads":     {`"reads": ["tools", "crates/protocol"]`, `"reads": ["."]`, "not the repository itself"},
		"no reads":                          {`"reads": ["tools", "crates/protocol"]`, `"reads": []`, "'reads' names what it reads"},
		"reads outside the repository":      {`"crates/protocol"]`, `"../other"]`, "inside the repository"},
		"a misspelt key":                    {`"one_pass": false`, `"onepass": false`, "unknown field"},
		"CI on a private repository":        {`"visibility": "public"`, `"visibility": "private"`, "'ci' is for a public repository"},
		"an unknown system":                 {`["windows", "macos"]}`, `["windows", "solaris"]}`, "'systems' is a list"},
		"an unknown kind":                   {`"kind": "rust"`, `"kind": "bazel"`, "'kind' is one of"},
		"an id used twice":                  {`"id": "tools"`, `"id": "app"`, "used twice"},
		"a tauri workspace, no frontend":    {`"frontend": {"reads": ["src", "index.html", "vite.config.ts"]}, `, ``, "names its 'frontend'"},
		"sidecars with nothing to package":  {`"sidecars": ["rightapp-engine"],`, `"sidecars": ["rightapp-engine"]}, {"id": "x", "kind": "tauri", "reads": ["a"], "frontend": {"reads": ["b"]}, "sidecars": ["y"],`, "'sidecars' are for a tauri workspace with a 'package'"},
		"own steps in a rust workspace":     {`"one_pass": false, "lib": false`, `"b": ["cargo check"]`, "steps are the standard's"},
		"a release with no version source":  {`{"file": "src-tauri/tauri.conf.json", "pointer": "/version"}`, `{}`, "'version' is"},
		"an unknown destination":            {`"gh-release"`, `"ftp"`, "'publish.kind' is"},
		"the wrong schema":                  {`"schema": 1`, `"schema": 2`, "'schema' must be 1"},
		"a variable that is not a name":     {`"VITE_API_BASE"`, `"VITE API"`, "not a variable's name"},
		"an artifact outside the build":     {`"release/bundle/dmg/*.dmg"`, `"../../secrets/*"`, "stays inside it"},
		"a check that takes the floor's id": {`"env": ["VITE_API_BASE"],`, `"checks": [{"id": "standard", "cmd": "true", "reads": ["a"]}],`, "the standard check's"},
	} {
		text := strings.Replace(valid, c.from, c.to, 1)
		if text == valid {
			t.Fatalf("%s: the case changes nothing", name)
		}
		if _, err := Parse([]byte(text)); err == nil || !strings.Contains(err.Error(), c.want) {
			t.Errorf("%s: want a refusal that says %q, got: %v", name, c.want, err)
		}
	}
}

func TestEveryProblemIsNamedAtOnce(t *testing.T) {
	_, err := Parse([]byte(`{"schema": 3, "app": "Bad Name", "visibility": "secret", "workspaces": []}`))
	if err == nil || !strings.Contains(err.Error(), "4 problem(s)") {
		t.Fatalf("four problems, named together, so that no run is spent finding them one at a time: %v", err)
	}
}
