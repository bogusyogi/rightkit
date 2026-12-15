# Live CI-only acceptance fixture

This fixture exercises the actual distributed `rightkit-gate --to ci-only`
request from the Windows and macOS qualification hosts. It is not a publisher
profile and does not dispatch another workflow from its child. The child uses
only `--to compile` through the exact archive produced by its parent candidate.

## Immutable source

After the RightKit and RustRight candidates have been committed, materialize the
fixture with the selected source pins and an unused public branch name:

```sh
node scripts/ci/gate-live-ci-only.mjs materialize \
  /new/fixture-directory RIGHTKIT_FULL_SHA RUSTRIGHT_FULL_SHA qualification/live-ci-only-CANDIDATE
```

This command writes files only. The integration owner commits those exact files
to the named dedicated branch and supplies its full commit as the parent's
`ci_only_fixture` input. The branch must continue to name that commit. No source
file has an arbitrary runtime substitution: metadata permits only the parent
RightKit commit, RustRight pin and immutable branch ref. The registered workflow
path is `.github/workflows/r22-qualification-proof.yml`; its distinct display
name is **Gate CI-only acceptance child**.

The parent reads the complete committed file set and every blob byte, regenerates
the expected set from these canonical templates, and rejects any added, missing
or changed file before dispatch. The child repeats this check against its pinned
parent source. A supplied fixture SHA cannot authorize an arbitrary workflow
that merely prints a green report. `selfcheck` exercises this production byte
verifier with a changed workflow, extra source file, deleted required test and
unknown metadata field. Those local controls dispatch nothing.

The producer performs this read-only check before dependencies or tools are
built: `verify-fixture FIXTURE_SHA ENGINE_SHA`. It fetches the public revision,
compares its bytes and pins, and checks the ref without executing fixture code.
The native parent repeats the same check immediately before the live request.

## Actual experiment

The fixture has a real Cargo executable and prebuilt Rust test program, an
executable frontend module, and a Go test that executes both verified products.
`CI_ONLY_CHILD=0` deliberately makes local build entry fail. The parent starts a
controlled held step under the real compile lease in a second gate home, sharing
the host's account compile lane and intermediate directory. The test asks the
engine for its actual paths in both homes and compares the shared directory,
identity registry, use records and lane lock; it does not infer sharing from a
directory name. That home has the same real pinned standard. The held step uses
the fixture's actual Rust workspace and pauses before Cargo. No Rust compile is
required to hold this scheduling boundary.

With that lane still occupied, the actual packed entry runs `ci-only`. Its
preflight must pass without exposing `GH_TOKEN` or `GITHUB_TOKEN` to application
checks. The request creates no local jobs, direct Go QA, build/test events or
compiling Go-driver calls. The Go observer is the existing qualification probe:
it delegates to the actual selected Go executable and records calls; it does
not produce a fake compiler or gate result.

The live GitHub child validates the gate's create-only binding ref and the exact
fixture commit/tree/request/run/attempt. It accepts exactly one active parent
workflow at its pinned RightKit commit, with `candidate-admission` completed
successfully. It downloads that attempt's original `gate-package` artifact,
validates `packed/manifest.json`, both packed archives, `stored-admission.json`,
`stored-outputs.json` and the exact test inventory, builds the exact pinned
engine, standard and observer once, then runs real Rust, Node and Go work through
the parent's archive. The production candidate reader has a local control that
rejects the retired flat archive layout as well as a wrong attempt or changed
generator bytes. No credential is passed to the compile step. The original native
consumer journeys remain responsible for Windows/macOS native compilation;
this child establishes the hosted half of each native caller's CI-only request.

After the actual child succeeds, the parent invokes the same request again and
requires the same bound run, a reused dispatch record, no second matching run,
and zero local work while the second home still owns the lane. The holder is
asked for fresh compile authorization after each request; a delayed parent
process-exit callback is not sufficient evidence. The holder is released and
its owned process is cleaned up even on failure. After release, its deliberately
disabled local build fails before Cargo; that controlled failure is separate
from the token-free child, which must actually compile and test successfully.

## Three fresh runners restore and advance the actual cache

The same child has three dependent hosted Linux jobs, using one reusable
composite action and the same fixture. Their actual job IDs and Linux boot IDs
must differ. The initial job builds the Linux engine, checker and observer once;
the next jobs download those byte-identical tools and the original parent
archive pair. They do not compile another engine.

| Phase | Required actual work | Independent observations |
|---|---|---|
| A | Execute the mixed Rust/frontend/Go consumer and save cache A. | Real compiler starts, Cargo artifacts, executed products, provider cache ID and byte size. |
| B | Restore A, commit one Rust source edit, compile/test that Rust workspace and save cache B under a new key. | Exact matched key, restored file-content inventory equal to A, changed Rust input and executable hashes, real compiler starts and a new hosted cache ID. |
| C | Restore B, recreate its exact Rust commit, then change only the declared recheck input. Invoke Cargo again with unchanged Rust source. | Exact B key/content, two actual Cargo calls, two `fresh` units, zero compiler starts, and the same B executable bytes and behavior. A gate-level job hit fails this proof. |

All cache locations come from the **packed generator's** `GATE_CACHE_PATHS_SCRIPT`
and the actual engine's `paths --json`. Restore and save use those six locations
and exclude transient Cargo lock sentinels. The workload uses real
`actions/cache/restore` and `actions/cache/save`; artifact transfer carries tools
and evidence, never substitutes for cache transfer. Every restored file is
inventoried by content and size; no timestamps or byte counts are fabricated.
The packed generator's changed-work rule must recognize the actual A and B
compilation before each save. The saved entry is then read from GitHub's cache
API; an action that warns and saves nothing cannot pass.

The observer delegates to actual Cargo, rustc, rustdoc and clippy-driver. Compiler
version/capability queries are excluded from compilation counts. Its successful
A/B observations establish that the same observer can see compilation before C
is allowed to claim none. C changes an input read by the wrapper solely to force
a compatible Cargo recheck; it does not alter or delete compiler data to obtain
the expected result.

This closes the concrete Rust cache restore/advance experiment when it passes.
It does not measure Go cache benefit (`go_benefit_measured: false`) or claim a
hosted destructive cache-mutation campaign. The first phase's actual Go consumer
outcome remains part of the original mixed report.

## Integration and evidence

Call the exported function from the parent qualification's credentialed step:

```js
await liveCIOnly({
  pkg, env, engine, archiveSha256, fixtureCommit,
  probe: summary.artifacts.find(a => a.name === 'probe').path,
  go: summary.go_binary,
  output: '/native-artifact/dispatch.json',
});
```

`env` is the real hosted environment. Its `RK_GATE`, `GATE_HOME`, `RUNNER_TEMP`,
repository, run and attempt identify the parent. The function does not invent a
host identity. The parent needs `actions: write` to dispatch and `contents:
write` for the production create-only gate-start ref. Supply its credential only
to this live step; source checks and compilation must not receive it. The child
has read-only repository and Actions permissions.

The parent writes `dispatch.json` (`rightkit.gate-live-ci-only/1`) and the exact
downloaded `dispatch-child.json` bytes (`rightkit.gate-live-ci-only-child/1`). The
first hashes and embeds the second. Both bind the parent run/attempt/source,
fixture request and source, actual child run, original archive digest and engine
pin. The child retains its real compile JSON and independent workload events.
The qualification join and publisher must preserve these exact files and compare
them with the original native artifact, alongside the existing native proof.
The child report adds `cache` (`rightkit.gate-hosted-cache/1`) with its three
source identities, real restore/save keys, provider byte sizes, exact restored
content hashes, compiler observations and verified product hashes. The parent
also authenticates the three recorded job IDs against the completed child run.

Each child job has an eight-minute cap, for 24 active minutes on its sequential
path. The parent request has a 25-minute cap and the controlled holder has its
own 30-minute bound; the parent workflow retains its separate whole-path caps.
These are bounds, not a measured completion-time claim or a queue-time guarantee.
Missing tools, ambiguous parents, a changed fixture, an unrelated green run,
missing real observations or unverified archive bytes fail acceptance. Until
this experiment actually runs successfully, its state is **implemented, not
live-verified**.
