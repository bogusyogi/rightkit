package generate

import (
	"encoding/json"
	"fmt"
	"strings"

	"rightkit/internal/policy"
	"rightkit/internal/spec"
)

// Workflow is a public application's one CI workflow.
//
// It is started only by the gate's third command (workflow_dispatch, the three inputs the gate sends), builds
// nothing before it has checked that it holds the exact 40-hex commit and tree the gate passed, and then runs
// the gate on each system the application names (Class A first, then compile/tests). Every untrusted input is
// passed through step `env:` variables (never interpolated into `run:` scripts).
func Workflow(s *spec.Spec, pol policy.Policy, systems []string) []byte {
	var b strings.Builder
	w := func(format string, args ...any) { fmt.Fprintf(&b, format+"\n", args...) }
	w("# %s", header)
	w("name: Gate")
	w("on:")
	w("  workflow_dispatch:")
	w("    inputs:")
	w("      expected_sha:")
	w("        description: The commit the gate passed on the machine that asked")
	w("        required: true")
	w("        type: string")
	w("      expected_tree:")
	w("        description: That commit's tree; a job that checks out anything else stops")
	w("        required: true")
	w("        type: string")
	w("      request_id:")
	w("        description: The gate's own name for the run that asked")
	w("        required: true")
	w("        type: string")
	w("run-name: Gate ${{ inputs.expected_sha }} (request ${{ inputs.request_id }})")
	w("permissions:")
	w("  contents: read")
	w("  statuses: write")
	w("jobs:")
	w("  gate:")
	w("    name: gate (${{ matrix.system }})")
	w("    strategy:")
	w("      fail-fast: false")
	w("      matrix:")
	w("        include:")
	for _, system := range systems {
		w("          - {system: %s, os: %s}", system, pol.CI.Runners[system])
	}
	w("    runs-on: ${{ matrix.os }}")
	w("    timeout-minutes: %d", pol.CI.TimeoutMinutes)
	w("    defaults:")
	w("      run:")
	w("        shell: bash")
	w("    steps:")
	w("      - name: Validate dispatch inputs before checkout")
	w("        env:")
	w("          EXPECTED_SHA: ${{ inputs.expected_sha }}")
	w("          EXPECTED_TREE: ${{ inputs.expected_tree }}")
	w("        run: |")
	w("          set -euo pipefail")
	w("          [[ \"$EXPECTED_SHA\" =~ ^[0-9a-f]{40}$ ]] && [[ \"$EXPECTED_TREE\" =~ ^[0-9a-f]{40}$ ]]")
	w("      - uses: %s", pol.Actions.Checkout)
	w("        with:")
	w("          ref: ${{ inputs.expected_sha }}")
	w("          persist-credentials: false")
	w("      - name: The commit and tree the gate passed, and no other")
	w("        env:")
	w("          EXPECTED_SHA: ${{ inputs.expected_sha }}")
	w("          EXPECTED_TREE: ${{ inputs.expected_tree }}")
	w("        run: |")
	w("          set -euo pipefail")
	w("          [[ \"$EXPECTED_SHA\" =~ ^[0-9a-f]{40}$ ]] && [[ \"$EXPECTED_TREE\" =~ ^[0-9a-f]{40}$ ]]")
	w("          test \"$(git rev-parse HEAD)\" = \"$EXPECTED_SHA\"")
	w("          test \"$(git rev-parse 'HEAD^{tree}')\" = \"$EXPECTED_TREE\"")
	w("          gate_home=\"$RUNNER_TEMP/gate-home\"")
	w("          if [ \"${RUNNER_OS:-}\" = \"Windows\" ] && command -v cygpath >/dev/null 2>&1; then gate_home=\"$(cygpath -w \"$gate_home\")\"; fi")
	w("          echo \"GATE_HOME=$gate_home\" >> \"$GITHUB_ENV\"")
	if pol.Actions.Cache != "" {
		// RR-02: the source index, workspace outputs, shared units and their local identities move together.
		prefix := "gate-home-${{ matrix.system }}-" + pol.Gate.Commit + "-${{ hashFiles('gate.json', '**/rust-toolchain.toml', '**/Cargo.lock') }}-"
		w("      - uses: %s", pol.Actions.Cache)
		w("        with:")
		w("          path: |")
		w("            ${{ runner.temp }}/gate-home/cache")
		w("            ${{ runner.temp }}/gate-home/builds")
		w("            ${{ runner.temp }}/gate-home/cargo-build")
		w("            ${{ runner.temp }}/gate-home/state/local-identities.json")
		w("            ${{ runner.temp }}/gate-home/artifacts")
		w("            ~/.cargo/registry")
		w("            ~/.cargo/git")
		w("          key: %s${{ inputs.expected_sha }}", prefix)
		w("          restore-keys: |")
		w("            %s", prefix)
	}
	w("      - uses: %s", pol.Actions.SetupGo)
	w("        with:")
	w("          go-version: '%s'", pol.Go)
	w("          cache: false")
	w("      - name: The gate, its standard check and RightKit, built from their pinned sources")
	w("        run: |")
	w("          set -euo pipefail")
	w("          ext=\"\"; if [ \"${RUNNER_OS:-}\" = \"Windows\" ]; then ext=\".exe\"; fi")
	w("          bin=\"$RUNNER_TEMP/gate-bin\"; mkdir -p \"$bin\" \"$RUNNER_TEMP/gate-home/cache\" \"$RUNNER_TEMP/gate-home/builds\" \"$RUNNER_TEMP/gate-home/artifacts\"")
	w("          fetch() { git init -q \"$2\" && git -C \"$2\" fetch -q --depth 1 \"https://github.com/$1\" \"$3\" && git -C \"$2\" checkout -q FETCH_HEAD; }")
	w("          fetch %s \"$RUNNER_TEMP/gate-src\" %s", pol.Gate.Repository, pol.Gate.Commit)
	w("          (cd \"$RUNNER_TEMP/gate-src/%s\" && go build -trimpath -ldflags \"-X main.commit=%s\" -o \"$bin/gate$ext\" . && go build -trimpath -o \"$bin/gate-standard$ext\" ./standard)", pol.Gate.Source, pol.Gate.Commit)
	w("          version=\"$(sed -n 's/^ *\"rightkit\": *\"\\([^\"]*\\)\".*/\\1/p' rightkit.json | head -n 1)\"")
	w("          [[ \"$version\" =~ ^[0-9]+\\.[0-9]+\\.[0-9]+([.-][A-Za-z0-9]+)*$ ]] || { echo \"invalid rightkit version: $version\" >&2; exit 1; }")
	w("          fetch %s \"$RUNNER_TEMP/rightkit-src\" \"refs/tags/v$version\"", pol.RightKit.Repository)
	w("          (cd \"$RUNNER_TEMP/rightkit-src/%s\" && go build -trimpath -ldflags \"-X main.version=$version\" -o \"$bin/rightkit$ext\" ./cmd/rightkit)", pol.RightKit.Source)
	w("          echo \"$bin\" >> \"$GITHUB_PATH\"")
	w("          \"$bin/rightkit$ext\" floor-pin \"$bin/gate-standard$ext\" > \"$RUNNER_TEMP/gate-home/floor.json\"")
	if usesPnpm(s) {
		w("      - name: pnpm, as package.json pins it")
		w("        run: corepack enable")
	}
	// A new runner has no registry cache. Keep the check offline and fetch only
	// the locked dependencies for the workspaces this system actually checks.
	for _, ws := range s.Workspaces {
		if ws.Kind != "rust" && ws.Kind != "tauri" {
			continue
		}
		manifest := ws.Manifest
		if manifest == "" {
			manifest = "Cargo.toml"
		}
		quote := func(value string) string {
			data, _ := json.Marshal(value)
			return strings.ReplaceAll(string(data), "$", `\u0024`)
		}
		w("      - name: Fetch locked dependencies before offline validation")
		if len(ws.Systems) > 0 {
			systems, _ := json.Marshal(ws.Systems)
			w("        if: contains(fromJSON('%s'), matrix.system)", systems)
		}
		w("        env:")
		w("          WORKSPACE_DIR: %s", quote(ws.Folder()))
		w("          CARGO_MANIFEST: %s", quote(manifest))
		w("        run: |")
		w("          cd -- \"$WORKSPACE_DIR\"")
		w("          cargo fetch --locked --manifest-path \"$CARGO_MANIFEST\"")
	}
	w("      - name: Class A, then compile, then tests, in one gate run")
	w("        env:")
	w("          EXPECTED_SHA: ${{ inputs.expected_sha }}")
	w("        run: rightkit compile --one-shot --commit \"$EXPECTED_SHA\"")
	w("      - name: This system's result, on the commit it built")
	w("        if: always()")
	w("        env:")
	w("          GH_TOKEN: ${{ github.token }}")
	w("          REPO: ${{ github.repository }}")
	w("          EXPECTED_SHA: ${{ inputs.expected_sha }}")
	w("          JOB_STATUS: ${{ job.status }}")
	w("          SYSTEM: ${{ matrix.system }}")
	w("          RUN_URL: ${{ github.server_url }}/${{ github.repository }}/actions/runs/${{ github.run_id }}")
	w("        run: |")
	w("          set -euo pipefail")
	w("          [[ \"$EXPECTED_SHA\" =~ ^[0-9a-f]{40}$ ]] || exit 1")
	w("          state=failure")
	w("          if [ \"$JOB_STATUS\" = \"success\" ]; then state=success; fi")
	w("          gh api \"repos/$REPO/statuses/$EXPECTED_SHA\" -f state=\"$state\" -f context=\"gate/$SYSTEM\" -f target_url=\"$RUN_URL\" > /dev/null")
	return []byte(b.String())
}
