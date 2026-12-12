# Design decisions

Each is a choice made in this design, what it was chosen over, and why. Owner
rulings are not here; they are in `OWNER-REQUIREMENTS.md`. Every one of these
can be overruled.

| # | Decision | Chosen over | Why |
|---|---|---|---|
| K1 | One program, `rightkit`, plus a sealed signer | Separate packages for the door, CI templates, release and a host launcher | Each extra package is a version to pin and a place for duplicated logic. The archive's `@rightkit/release` reached 92,030 lines in 429 files (`HANDOFF.md`, item 3) doing what the gate now does. |
| K2 | Go, standard library only | Node, which the old door used | Works in a repository with no Node (Rust libraries, Go services). Same toolchain as the gate; built in CI in seconds from a pinned source; one static file to pin by digest in `floor.json`. |
| K3 | One hand-written file per application | The fixture's ten or more (`right-release.config.json`, `rightkit-mandatory.json`, `ci/gate.config.json`, `switches.json`, exception ledgers) | "An application should declare what is specific to itself." Only build and release facts are here; product files (legal, QA journeys) are outside this design's scope. |
| K4 | Generated files are committed and compared, not produced at build time | The gate reading `rightkit.json` directly; generating in a setup step | The gate reads only the commit's `gate.json` and is not to be changed (G10, G14). Committed output keeps the step list in git history and lets the floor compare bytes. |
| K5 | Drift is checked by the floor, not by a check the list names | A `rightkit-sync` entry in `checks` | A list can drop its own checks. It cannot drop the floor. |
| K6 | The floor is RightKit starting `gate-standard`, both pinned | RightKit re-implementing the standard; two floor entries | One implementation of each rule. `floor.json` takes one command; the gate pins its leading programs. |
| K7 | Compatibility is byte equality of generated files; no version rule | "application pins exact RightKit version, machine must match" | A RightKit release that changes nothing for an application should not force a commit in it. Twenty-seven repositories make every forced commit expensive. |
| K8 | The door uses the resident gate by default; `--one-shot` needs a home of the run's own | Auto-detecting CI | A one-shot run has its own budget and cache. On the owner's machines that is the archive's row L11 ("an agent redirected the cache by a variable; four runs cold"). |
| K9 | A busy answer is watched, never re-asked; a timeout is never retried | Retry loops | Archive rows L66, L74, L75 (HOLD files, wait loops, refused second runs). The gate owns the queue. |
| K10 | No preliminary CI job | A Linux Class A job first | `docs/LIFECYCLE.md`, last section. |
| K11 | CI evidence for release is GitHub's record of the workflow run, not the gate's dispatch record and not a commit status | Reading `<GATE_HOME>/dispatches`; trusting a status | A dispatch is a start. A status can be posted by anything with push access. A finished run of the named workflow on the named branch, titled with the commit, whose first steps verify commit and tree, is the result itself. The status is still posted, for branch protection (X: B10, E1). |
| K12 | Release reads the version from the commit, checks "already published" and CI before the gate run | Checking after packaging | Objective O2 applied to release: nothing is built to discover what a lookup can tell. |
| K13 | Publication hashes before and after upload against two independent records, and writes the record last | Trusting the store path, or a result file | X: E2. A release with no `release.json` is not published; a partial upload is repeated, not trusted. |
| K14 | Each machine publishes its own system's files under `<version>/<system>/` | One machine gathering all systems | No cross-machine compilation (SSOT D33, D42) and no shared state between the Dell and the Mac. |
| K15 | Four workspace kinds; `rust`, `tauri` and `go` take no step overrides | A step list the application can edit freely | G14. An application that needs its own commands says so with `custom` and is then judged by the standard like any other. |
| K16 | Tauri sidecars: cleared bundle configuration on every compile and on the test run; staged and bundled in `package` | Staging before the first compile | It is what `STANDARD.md` S3 and `gate-standard` require. The test step must get the same value as `b` or Cargo would recompile in the test lane, which the gate refuses. |
| K17 | Tauri features are named once and applied to every compile | Letting the bundler pick its own | A different feature set is a different set of units: the bundler would compile the dependency tree a second time. |
| K18 | `collect` writes a content-only manifest into the stored output | Declaring bundle files directly as outputs | File names carry the version, so declared paths would change with every release; and the manifest gives verification a second record, made at package time. |
| K19 | Signing is a separate sealed program with machine-held configuration | Signing inside the bundler with secrets in `env` | A declared variable's value is in every cache key and reaches every step. A secret must be in neither. |
| K20 | `--keep-going` is not generated | Old ruling GC-T16 (29 Oct): every compile reports every failure | The standard's step shape (S5) was measured without it, and Class A plus one pass removes most of its value. It is one policy line if the owner wants it; it should be measured first. |
| K21 | No `init` command, no hook, no doctor checks beyond gate and floor | A scaffolder | The reference applications are the templates. Fewer commands, fewer versions of the truth. |
