# Acceptance tests for the four gate routes

This specification links every archive entry to an experiment. [The matrix](https://github.com/bogusyogi/rightkit/blob/1dbed8b6920c787984410ac2670c893e9f02971a/docs/gate-acceptance/README.md) determines which behavior is required today. An excluded observation imposes no gate rule. For unresolved reports, collect evidence before deciding the cause. For revised items, use the corrected requirement even if a historical test expected something different.

Each group describes how to reproduce a passing control, inject one failure and determine the result. Apply it separately to every linked requirement. A group covers multiple inputs. It is a test design, not evidence of execution. The matrix distinguishes an identified test from a historical replay and from partial coverage.

## Four mandatory route experiments

Select a public revision R with a valid preflight, a real test and a startable workflow. Use fresh evidence for each independent control. Record the exact engine, launcher archive digest, revision, tree, declared inputs, test outcomes, jobs and dispatch ID. Verify a shared compiler directory across gate homes and separately owned final outputs.

| Request | Change one condition | Required result |
| --- | --- | --- |
| `--to preflight` | Corrupt one required input. Repeat without changing it. Restore the input. | Both bad requests identify the same failing check. A valid request and its warm repeat pass. No compile or CI. |
| `--to compile` | Change only an output-free required test so it fails while retaining intact build bytes. | The launcher fails, the stored result names the test and release admission refuses. Repair the input and verify the required test runs. |
| `--to ci` | Break the local build after preflight. Then repair it and fail the matching hosted job. | No dispatch on local failure. A red hosted conclusion is also a failure. A green run for another commit cannot change it. |
| `--to ci-only` | Hold the local compiler lane in a second gate home. Use a revision with deliberately failing local build work. Also test a bad preflight and private origin separately. | The overload route never requests the lane. Only a public revision with successful preflight starts a single hosted run. The launcher waits for that run. Count zero local builds, tests and broker jobs. |
| Both CI routes | Change the requested SHA, tree, ID, run, workflow path or required native result. Request a workspace filter. Retry a recorded dispatch. | Reject conflicting evidence and scoped starts. An accepted dispatch is pending until the matching run succeeds. Never duplicate it. |
| Same tree, new parent | Commit an unchanged tree with a different parent. | Recompute checks that read the commit range. Reuse unchanged file-only checks. |

The installed host resolver supplies the same verified launcher. `check` is a compatibility alias. Packaging and publication have separate release commands.

## Observation index

| Archive ID | Decision | Case groups | Specific acceptance condition |
| --- | --- | --- | --- |
| L0 | Outside | [A01](#a01) | Keep the owner decision attached to the request. No additional gate prompt. |
| L1 | Revised | [B04](#b04), [I04](#i04) | An isolated candidate can qualify with its own supported parser. It cannot replace the active pin on failure. |
| L2 | Outside | [A02](#a02) | Keep one authoritative expected outcome per case, independent of the implementation. |
| L3 | Outside | [A03](#a03) | Review the changed scope and candidate. Avoid encoding review loops in the binary. |
| L4 | Outside | [A02](#a02) | Each limit needs a decision or measurement and a named owner. |
| L5 | Outside | [A02](#a02) | Keep one versioned test definition and its rationale together. |
| L6 | Active | [A04](#a04), [C02](#c02), [I03](#i03) | Reject invalid flags and stale generated inputs together, before a compiler starts. |
| L7 | Revised | [A02](#a02), [C01](#c01) | Run preflight once outside the compile lane. A failure submits zero builds. |
| L8 | Outside | [A04](#a04), [J01](#j01) | Cite current revision and run evidence before reporting failure. |
| L9 | Active | [A05](#a05), [I04](#i04) | Compare actual binary to the selected pin before any command except identity lookup. |
| L10 | Active | [I02](#i02), [I04](#i04) | Require both native consumers to accept the same release bytes before installation. |
| L11 | Active | [B01](#b01), [D02](#d02) | Reject unapproved local cache and engine paths. Keep isolated candidate homes in CI only. |
| L12 | Outside | [A05](#a05) | Exercise the promised command before describing its effect. |
| L13 | Outside | [A02](#a02) | Derive expected behavior independently and compare it to real gate outputs. |
| L14 | Outside | [A08](#a08) | Diagnose machine access separately. |
| L15 | Outside | [A02](#a02) | Retain current folder ownership and delete superseded advice. |
| L16 | Outside | [A01](#a01) | Close the review item only after the corrected document is available. |
| L17 | Outside | [A06](#a06) | Preserve the scope of the instruction. |
| L18 | Outside | [A01](#a01) | Resolve objections against the agreed outcomes. |
| L19 | Active | [F01](#f01), [F03](#f03) | Kill the runner and require the next ordinary request to proceed without reboot. |
| L20 | Active | [E05](#e05), [F01](#f01), [J02](#j02) | A busy service stays observable without scanning all past results. |
| L21 | Outside | [A05](#a05), [J01](#j01), [J02](#j02) | Require the run interval when making a timing claim. |
| L22 | Active | [A02](#a02) | Compare final process arguments for the exact route against an independent fixture. |
| L23 | Active | [A03](#a03) | Require a good control and one named failure for each changed rule. Reject a setup failure as a catch. |
| L24 | Revised | [D05](#d05), [E01](#e01), [J02](#j02) | Use actual compile lease intervals. On one host two compile workloads must never overlap. |
| L25 | Active | [D07](#d07), [J02](#j02) | Count Git invocations across project sizes and reject per-path fan-out. |
| L26 | Active | [D02](#d02) | Change only launcher paths and ephemeral variables. Compatible sidecar work must stay warm. |
| L27 | Revised | [E01](#e01), [J02](#j02) | Correct L24. Count lease owners and trace parentage separately from children. |
| L28 | Unresolved | [D07](#d07), [J02](#j02) | Separate process count from latency and isolate host contention before attribution. |
| L29 | Revised | [A07](#a07), [H01](#h01), [H02](#h02), [I02](#i02), [I04](#i04) | Replace the named-app requirement with real capability cases through the packed launcher, release reader and admission. |
| L30 | Outside | [A06](#a06) | Collect independent failures in one candidate qualification. |
| L31 | Active | [B05](#b05), [D01](#d01), [G01](#g01), [H01](#h01) | Run the actual command from a nested directory and require the selected manifest and executable. |
| L32 | Outside | [A08](#a08) | Follow the current installation procedure. No host trust refresh in developer builds. |
| L33 | Active | [B01](#b01), [C04](#c04) | Change declared dependency inputs on the selected commit and verify every reader sees the new plan. |
| L34 | Revised | [C07](#c07), [H05](#h05) | Check the requested provider and signing capabilities at release time. Never require an unrelated host. |
| L35 | Active | [B01](#b01), [I04](#i04) | Resolve the same candidate engine revision on both platforms before unpacked CLI tests. |
| L36 | Active | [B06](#b06), [C01](#c01) | The pinned standard must run before app code. A changed checker invalidates cached preflight. |
| L37 | Outside | [A03](#a03) | Use current review requirements without recreating retired approvals. |
| L38 | Active | [F01](#f01), [J01](#j01) | Use the lease and process start identity. An unrelated shell must not hold up a release. |
| L39 | Outside | [A01](#a01) | Keep holds limited to their stated scope. |
| L40 | Active | [B05](#b05), [B06](#b06), [H01](#h01) | Exercise the real internal release path after compile. Reject unsupported public stages before executing anything. |
| L41 | Active | [B02](#b02), [B06](#b06) | Inspect the complete generated command list, including signing hooks, before compilation. |
| L42 | Active | [H01](#h01), [H03](#h03) | Read verified target path and digest after cold and warm runs, then exercise the actual packaging recipe. |
| L43 | Outside | [H05](#h05) | Retain distribution scans on final products. Gate qualification cannot grant a product scan pass. |
| L44 | Outside | [C03](#c03), [H05](#h05) | Exercise the real shared component under release policy. Do not waive the scanner globally. |
| L45 | Active | [C07](#c07), [G02](#g02), [H02](#h02) | A product that requires journeys must supply the actual journey outcome. Reject substitution by other tests. |
| L46 | Active | [H05](#h05) | Verify the qualified artifact through provider-specific admission without uploading. Reject unsupported providers. |
| L47 | Revised | [B02](#b02), [C07](#c07), [G02](#g02), [H05](#h05) | Exercise actual release prerequisites for the product. A preflight pass makes no claim about release readiness. |
| L48 | Active | [A04](#a04), [G02](#g02), [H02](#h02) | Require the expected executable observation on that platform. Zero applicable tests cannot satisfy a required case. |
| L49 | Outside | [A05](#a05) | Check the selected manifest and lock before making a dependency claim. |
| L50 | Outside | [E03](#e03), [F04](#f04) | Keep the app QA data directory isolated from helper traffic. |
| L51 | Outside | [E03](#e03), [F04](#f04) | Use explicit QA ownership and release rather than wall-clock dates. |
| L52 | Outside | [E03](#e03), [F04](#f04) | Prevent helper writes to live QA data outside the gate. |
| L53 | Active | [D01](#d01) | Changing the selected tree or moving HEAD must stop the result from being admitted. |
| L54 | Outside | [A03](#a03) | Check repository workflow separately from execution. |
| L55 | Unresolved | [E03](#e03), [F04](#f04) | Capture the offending process and affected snapshot. Do not infer a gate failure. |
| L56 | Outside | [A08](#a08) | Separate access diagnosis from qualification. |
| L57 | Unresolved | [B05](#b05), [G01](#g01), [G03](#g03) | Keep the actual invocation and reason. Exercise a supported clippy command and verify no extra build. |
| L58 | Outside | [A05](#a05), [J01](#j01) | Report the specific failed rule and observable effect. |
| L59 | Active | [A06](#a06), [C02](#c02), [F04](#f04), [J01](#j01) | Run each host's actual commands and require process evidence, native targets and matching tool versions. |
| L60 | Outside | [A05](#a05), [C02](#c02) | Distinguish missing preflight coverage from execution order using the actual trace. |
| L61 | Outside | [A02](#a02) | Review the whole contract and release evidence for the selected revision. |
| L62 | Outside | [A01](#a01) | Do not put conversation retry behavior in the gate. |
| L63 | Outside | [A01](#a01) | Use the applicable owner decision. |
| L64 | Outside | [A01](#a01) | Record requested outputs in the handoff. |
| L65 | Outside | [A05](#a05) | Keep a reported finding distinct from a verified reproduction. |
| L66 | Revised | [E01](#e01), [E03](#e03) | Replace broad holds with one compile lease. While a test runs, an independent compile can start. |
| L67 | Revised | [D05](#d05), [E01](#e01), [E04](#e04) | One active compile workload per host is intentional. Group compatible units and reject duplicate compiles, preserving Cargo parallelism. |
| L68 | Outside | [A02](#a02) | Resolve a rule against its latest dated decision. |
| L69 | Revised | [E01](#e01), [E02](#e02), [E05](#e05) | Use the queue, preserve accepted job identities and account for contention within one deadline. |
| L70 | Outside | [A06](#a06) | Check native targeting at L102. Do not add coordination policy to the scheduler. |
| L71 | Active | [D05](#d05), [E01](#e01), [G03](#g03) | Compare equivalent compatible units through generated app and package plans. Require one compilation per compatible unit. |
| L72 | Outside | [A02](#a02) | Include the governing decisions with evidence for review. |
| L73 | Outside | [A02](#a02) | Use the output and lease rules at L67 and L128. |
| L74 | Revised | [E02](#e02), [E03](#e03) | Remove the blanket wait. Preflight and independent testing may proceed during a compile. |
| L75 | Active | [E02](#e02) | Queue a different commit while the first owns the workspace. The next job runs once after release. |
| L76 | Outside | [A01](#a01) | Use L75 for the executable requirement. |
| L77 | Outside | [A06](#a06), [E02](#e02) | Do not recommend promotion while an applicable mandatory failure is unresolved. |
| L78 | Outside | [A08](#a08), [C07](#c07) | Check capabilities in the real signing context without exposing credentials. |
| L79 | Outside | [A05](#a05), [C07](#c07) | Only actual release blockers may require intervention. |
| L80 | Unresolved | [A08](#a08) | Run a real access check in the appropriate context. Do not generalize an environment failure. |
| L81 | Unresolved | [A05](#a05), [D03](#d03) | Record cache owner and key before attributing invalidation. |
| L82 | Active | [B05](#b05), [H04](#h04) | Reject an invalid scope before work. A valid path with spaces must resolve unchanged. |
| L83 | Active | [C02](#c02), [D01](#d01) | Test the selected package metadata before expensive work. Isolate checkout and QA ownership at L50 and L53. |
| L84 | Active | [D02](#d02) | Warm the build, repeat the identical request and require zero avoidable compiler invocations. |
| L85 | Active | [F04](#f04) | Observe console windows on Windows, including child commands. Headless process flags alone cannot prove interactive behavior. |
| L86 | Active | [D02](#d02), [D05](#d05) | Verify compatible units stay warm and required tests consume the declared binary. Different unit identities must explain any rebuild. |
| L87 | Active | [D07](#d07), [E04](#e04), [E05](#e05), [J02](#j02) | Attribute elapsed time to non-overlapping waits and active work. Report unknown spans explicitly. |
| L88 | Outside | [A03](#a03), [H05](#h05) | Use current trusted candidate promotion. Do not restore retired approval files. |
| L89 | Outside | [A06](#a06), [I03](#i03) | Collect independent failures before rebuilding the candidate. |
| L90 | Active | [G02](#g02), [G03](#g03), [I03](#i03) | Execute applicable non-compiling contract tests before packing. A failing unit must prevent publication. |
| L91 | Active | [G02](#g02) | The managed preflight route must exercise applicable fast checks without packing or taking the Rust compile lane. |
| L92 | Outside | [A06](#a06) | Use the complete expected case set for release. Track blocked cases as unmeasured. |
| L93 | Active | [C02](#c02) | Run the current issue and contract check against the pending range with Git history. Ignore trunk commits already judged. |
| L94 | Revised | [D02](#d02) | Use a safe miss to recompute and explain the changed input. Never trust a stale hit. |
| L95 | Active | [D02](#d02) | Hold both unchanged reuse and changed-input invalidation as separate controls. |
| L96 | Revised | [E02](#e02), [E05](#e05), [J02](#j02) | Measure ready-but-idle intervals separately from necessary queueing. Preserve the whole-request deadline. |
| L97 | Active | [G02](#g02), [G03](#g03), [I03](#i03) | Introduce a failing fast check and require that no package command starts. |
| L98 | Active | [F02](#f02), [F03](#f03), [H02](#h02), [J01](#j01) | Cancel mid-run. Require one durable result, reason, attribution where available and successor progress. |
| L99 | Revised | [B04](#b04) | Use a separately pinned candidate test before adoption. Check both valid and invalid new declarations. |
| L100 | Active | [F01](#f01) | Busy must remain distinguishable from unavailable without a whole-store scan. |
| L101 | Revised | [C07](#c07) | Verify that release-only tools and credentials are unnecessary for preflight and compile. |
| L102 | Revised | [C07](#c07) | Apply platform selection to the plan before work. Reject foreign compile jobs. |
| L103 | Active | [B05](#b05), [H04](#h04) | Reject unknown revisions and unsupported flags before work begins. |
| L104 | Revised | [A07](#a07), [I04](#i04) | Use real buildable capability fixtures independent of any named app. Product QA stays with each product. |
| L105 | Active | [C01](#c01), [C02](#c02), [G03](#g03) | Name all independent cheap failures before the first compiler or dispatch. Verify with multiple seeded errors. |
| L106 | Outside | [A06](#a06) | Keep a single qualification result per candidate with all applicable consumers. |
| L107 | Outside | [A06](#a06) | A mandatory missing or red check blocks promotion. |
| L108 | Outside | [A01](#a01) | Replace only the rule superseded by the later decision. Keep its earlier incidents. |
| L109 | Outside | [A06](#a06), [D01](#d01), [E05](#e05) | Verify selected commit, route, environment and evidence before marking the run qualified. |
| L110 | Outside | [A05](#a05) | Require the actual diff and matching result before closing a claim. |
| L111 | Unresolved | [F01](#f01), [J01](#j01) | Name the unreadable record and its phase. Keep corrupt active state distinct from stale state. |
| L112 | Revised | [E01](#e01), [E02](#e02), [E05](#e05) | Coalesce compatible units and account for necessary waits. Only one host compile may own shared intermediates. |
| L113 | Active | [F02](#f02), [H02](#h02) | Write success under a live runner lock. Both wait and CI must withhold completion until release. |
| L114 | Active | [F02](#f02) | Overlap reading and replacement. A transient read failure cannot turn a live job into unknown. |
| L115 | Active | [F02](#f02) | At every queue handoff, a returned job ID must resolve to a queued, running or terminal record. |
| L116 | Active | [F03](#f03) | Force a write failure. Preserve state through recovery, release dead ownership and avoid an invented pass. |
| L117 | Active | [F03](#f03) | Reuse a parent ID on Windows. Do not follow or terminate the unrelated replacement. |
| L118 | Active | [D04](#d04), [H03](#h03) | Edit one product. Rerun only its producer and affected dependents. |
| L119 | Active | [D02](#d02) | Retain build reports and split debug information on an unchanged repeat. Require zero extra builds. |
| L120 | Active | [D08](#d08) | Read a cached checkout then trim. Preserve the recently used checkout and retire the inactive control. |
| L121 | Active | [C06](#c06) | Check literal HEAD and tags on the managed copy. Changed refs invalidate relevant consumers while the unchanged copy remains warm. |
| L122 | Active | [E02](#e02) | Hold A, queue B, check C. B still completes exactly once after A. |
| L123 | Active | [E04](#e04) | Reject non-finite or excessive local values. Preserve the separate hosted-runner policy. |
| L124 | Revised | [E04](#e04), [F03](#f03) | The old token pool has gone. Cancel an active tool and require the next eligible job to acquire the lane. |
| L125 | Active | [D04](#d04), [E04](#e04) | Cause an edit in one check. Name it without rerunning all checks. |
| L126 | Active | [D02](#d02), [D04](#d04) | Change only a downstream package command. Do not rerun unchanged tests. |
| L127 | Active | [C06](#c06) | Retain a valid parent output inside the repository. Refuse one that escapes. |
| L128 | Revised | [D05](#d05), [E01](#e01) | Keep distinct final targets and one shared Cargo intermediate directory. A second workspace reuses compatible units. |
| L129 | Unresolved | [C06](#c06) | Trace the exact output path and declared owner before assigning cause. |
| L130 | Unresolved | [D02](#d02) | Hold effective inputs constant, change installation path and verify actual repeat work. A contrary report does not prove a regression. |
| L131 | Unresolved | [D05](#d05) | Compare compiler unit identities in build and verification. Count a duplicate only for equal inputs and matching scope. |
| L132 | Revised | [C03](#c03), [D03](#d03) | Enforce the reviewed content exception, reject edits to that file and separately measure the induced rebuilds. |
| L133 | Active | [D06](#d06) | Record keys, restored bytes and reuse at the consumer. A nominal restore without compatible units cannot count as warm. |
| L134 | Active | [D03](#d03) | Change a profile in a nested manifest and require a named preflight refusal. |
| L135 | Active | [D06](#d06) | Save A, restore A and produce B. A fresh runner must be able to restore B. |
| L136 | Active | [D06](#d06) | Compare two equivalent hosted requests. Verify real compiler reuse at the selected paths. |
| L137 | Active | [C04](#c04), [D04](#d04) | Reject an unjustified whole-repository read. An unrelated edit must preserve unaffected work. |
| L138 | Active | [C04](#c04), [C06](#c06) | Remove a setup read or product. Require the standard to identify the missing declaration before work. |
| L139 | Active | [B06](#b06), [D05](#d05), [E03](#e03), [G02](#g02) | A Rust test spawning a compiler is refused outside the compile lane. Verify normal prebuilt tests still run. |
| L140 | Unresolved | [E04](#e04), [J02](#j02) | Record lease intervals and memory pressure independently. Reject unsafe admission without assuming the historical cause. |
| L141 | Active | [B01](#b01), [I01](#i01) | Render all active routes. Verify the distributed launcher reaches the pinned engine on each supported workspace. |
| L142 | Active | [D06](#d06) | Confirm save and restore for the actual active language paths. Measure whether the next run reuses them. |
| L143 | Active | [J01](#j01), [J02](#j02) | Emit or retain sufficient evidence to separate fresh units from compiler invocations. |
| L144 | Unresolved | [D06](#d06), [J02](#j02) | Measure compatible repeated Go work under the actual toolchain. Preserve Go caches independently of Rust targets. |
| L145 | Active | [D06](#d06), [E05](#e05) | Exercise restore and enforce the whole critical path, including host checks and cleanup. |
| L146 | Revised | [A07](#a07), [B02](#b02), [I04](#i04) | Run the packaged launcher on a real generated capability fixture. Never infer product readiness from engine-only tests. |
| L147 | Active | [B06](#b06), [G01](#g01) | Provide two gate homes. Stand-ins may reach the selected native tool once and must not recurse. |
| L148 | Active | [F03](#f03) | Change boot or group-leader identity. Cleanup must leave unrelated processes alone. |
| L149 | Active | [A06](#a06), [G01](#g01) | Exercise wide commands, response files, doctests and generated build records through the same packaged command. |
| L150 | Active | [C05](#c05) | Request an allowed missing toolchain concurrently. Require one complete install and no hidden installation from a step. |
| L151 | Active | [D08](#d08) | Exit success and failure paths and verify every harness-owned temporary program is removed. |
| L152 | Active | [D03](#d03) | Update the tool between requests and invalidate affected keys. A failed nested probe blocks the request. |
| L153 | Active | [G01](#g01) | Run a wide graph including doctests. Verify real response file handling without narrowing arguments. |
| L154 | Active | [B02](#b02), [C01](#c01) | Run the pinned standard on generated outputs before invoking app actions. Fail drift by field. |
| L155 | Unresolved | [C02](#c02) | Report missing host libraries before scheduling relevant native work. Distinguish environment from source failure. |
| L156 | Unresolved | [J02](#j02) | Track placement separately. No success or gate-defect diagnosis follows from an unavailable runner. |
| L157 | Active | [C04](#c04), [D04](#d04) | Remove one discovered dependency at a time. Name the missing read and invalidate only dependent work. |
| L158 | Active | [C02](#c02) | Remove a needed executable. Require a named refusal before any work starts. |
| L159 | Active | [B03](#b03) | Permit a clean non-Rust project. Discover nested Rust projects and validate their actual configuration. |
| L160 | Active | [D03](#d03) | Change the effective linker on an otherwise warm request. Gate-owned configuration alone must not invalidate work. |
| L161 | Active | [C02](#c02), [I01](#i01) | Make the selected public workflow unavailable. Refuse both CI routes before local compilation or dispatch. |
| L162 | Active | [C04](#c04) | Remove a sidecar, change a variable or hardcode a target. Each breach must produce its own rule. |
| L163 | Active | [B06](#b06), [G01](#g01) | Run an unnamed invocation with the wrong profile. Require the same refusal as the named form. |
| L164 | Active | [C06](#c06) | Change a product while retaining its marker. Invalidate that setup and all affected steps. |
| L165 | Active | [C06](#c06), [H03](#h03) | Resolve the existing aliased parent. Allow a missing child inside the root and reject an escaping child. |
| L166 | Active | [A04](#a04) | Verify the control works and require the seeded rule before declaring a catch. |
| L167 | Active | [A04](#a04) | Require the intended rule and negative control independently. A different failed check cannot count. |
| L168 | Active | [D01](#d01) | Use the selected base explicitly without relying on origin/main. Refuse invalid waivers. |
| L169 | Revised | [B01](#b01), [H05](#h05) | Read verified stored outputs and required outcomes for this candidate. Keep release signing separate. |
| L170 | Active | [B05](#b05), [H01](#h01), [H04](#h04) | Exercise all four public routes. Reject selectors that cannot match the requested scope. |
| L171 | Active | [B03](#b03), [G02](#g02) | Require an actual web build, the expected output and a failure that propagates to the launcher. |
| L172 | Active | [F03](#f03) | Exit the parent while the child remains. A new owner must acquire the lock once safe. |
| L173 | Outside | [A03](#a03), [I04](#i04) | Require reviewed tree and protected landing evidence for the actual commit. |
| L174 | Active | [I01](#i01), [I02](#i02) | Require the exact bound hosted conclusion on both CI routes. Pending, cancellation and another revision cannot pass. |
| L175 | Active | [B06](#b06), [G01](#g01) | Validate every command, including wrapped forms. Reject unauthorized folder changes and destructive cache operations before execution. |
| L176 | Active | [D04](#d04), [H02](#h02), [H03](#h03) | Invalidate the earlier result when a later step changes its output, including matching-size changes. |
| L177 | Active | [E05](#e05), [J02](#j02) | Use one horizon for setup, queue, work and cleanup. Reconnect never extends it. |
| L178 | Revised | [B03](#b03), [B04](#b04) | Use the candidate parser in isolation. Accept a valid Go module without a Rust build step and refuse an invalid shape. |
| L179 | Active | [F02](#f02) | Observe an accepted ID immediately through all handoffs. Never report it missing. |
| L180 | Active | [B03](#b03) | Accept a valid pinned standard declaration and separately reject malformed ordinary commands. |
| L181 | Active | [C03](#c03) | Accept diagnostic-only text. Reject a real lookup even on a mixed line. |
| L182 | Revised | [I01](#i01) | Retire the old exception. Reject push and pull-request triggers, including on main. |
| L183 | Active | [C03](#c03) | Accept exactly the reviewed content. A one-byte edit must restore refusal. |
| L184 | Active | [I03](#i03) | Use exact rendered commands for both host targets. A missing target or profile must still fail. |
| L185 | Active | [I03](#i03) | An edit to a global planner input must select all impacted proof or refuse with an explicit reason. Never report empty success. |
| L186 | Active | [H01](#h01) | Pass actual stored build through the packaged compile reader. Accept build and stronger package, refuse weaker check. |
| L187 | Active | [H03](#h03), [H05](#h05) | Resolve and hash the actual stored file from the package working directory. Reject stale neighboring archives. |
| L188 | Active | [H02](#h02), [H05](#h05) | Keep archive bytes intact and fail a mandatory test with no outputs. A stored pass, consumer or promotion must not survive. |
| L189 | Revised | [D06](#d06) | Cache the actual shared intermediate directory and verify fresh-unit reuse on another runner. |
| L190 | Active | [B02](#b02), [C01](#c01), [I01](#i01) | Render the real workflow. Alter or remove the pinned floor and require a refusal before app code runs. |
| L191 | Active | [E05](#e05), [I02](#i02) | Require native job bounds and an admitted critical path within the request policy. Do not add a second watcher. |
| L192 | Active | [C02](#c02) | Remove the extractor used by the real package path. Report the missing tool before execution. |
| L193 | Active | [C05](#c05) | Start both real consumers against an allowed missing pin. Exactly one installer owns it. |
| L194 | Active | [C06](#c06), [H03](#h03) | Exercise the same accepted and escaping paths in each native caller, including nonexistent children. |
| L195 | Active | [D08](#d08) | Expire the last private output after a shared hit. Preserve its checkout and remove the idle control. |
| L196 | Active | [D07](#d07), [J02](#j02) | Count actual child starts across no-op repeats and edited files. Per-file Git queries must stay absent. |
| L197 | Unresolved | [D07](#d07), [J02](#j02) | Use interval union, disclose unknown time and keep diagnostic comparison off the mandatory build path. |
| L198 | Revised | [I01](#i01) | Make explicit dispatch the only hosted trigger. Validate the generated and committed workflows. |
| L199 | Outside | [A05](#a05), [J01](#j01) | Require the exact operation and failure before making a claim about lock maintenance. |
| L200 | Active | [B07](#b07) | Resolve locked dependencies offline. Add a member without refreshing the lock, require a red preflight and verify recovery after refresh. |
| L201 | Active | [G02](#g02), [H02](#h02), [J01](#j01) | Fail just a Go test. Preserve nonzero CLI and job results while keeping Go QA outside the Rust compile lane. |
| L202 | Active | [J01](#j01) | Observe progress while the job is held. On failure retain the reason and step, with machine-readable output intact. |
| L203 | Active | [D08](#d08), [F03](#f03) | Cancel during trim. Preserve valid products, release the waiter and allow the next eligible request to proceed. |
| L204 | Active | [H04](#h04) | After green preflight require blank, duplicate and unknown workspace requests to exit 2. Verify digest on a valid request. |
| L205 | Active | [B01](#b01), [I04](#i04) | Compare the selected engine with launcher and generated workflow pins and refuse any mismatched candidate. |
| L206 | Active | [B01](#b01), [H01](#h01), [I04](#i04) | Exercise the actual unpacked launcher with pinned host placement on both runners. Reject disallowed overrides. |
| L207 | Active | [B02](#b02) | Compare pre- and post-generation semantics, including custom actions, and require an idempotent second render. |
| L208 | Active | [H03](#h03), [H05](#h05) | Verify the exact archive, trusted run and both native outcomes before upload. Missing evidence, repacking or a changed commit must fail. |
| L209 | Outside | [I02](#i02), [I04](#i04) | Require an exact candidate pair with successful native qualification before recommending installation. |
| L210 | Outside | [A06](#a06) | Scope delivery independently of unrelated package work. |
| L211 | Outside | [A01](#a01), [I02](#i02), [I04](#i04) | Qualify the pair in hosted CI first. Installation and product QA follow. |
| L212 | Unresolved | [I04](#i04), [J01](#j01), [J02](#j02) | Preserve the failed main run and bounded step diagnostics. A different green commit cannot explain or clear it. |
| L213 | Active | [J01](#j01) | Retain terminal workspace, step and bounded output after successful preflight, including cache hits. |
| L214 | Active | [F02](#f02) | Overlap real reader and replacement. The writer succeeds and a new read sees the replacement. |

## A01

**Decisions stay settled** · Evidence and scope · L0, L16, L18, L39, L62, L63, L64, L76, L108, L211

**Control** — Replay the recorded scope and current owner decisions before planning a run.

**Change one condition** — Ask again for settled authority, extend a hold to another project, or require a laptop before CI.

**Required observation** — Flag the contradictory instruction and cite the later decision. End a stop once. Never add an approval step to the gate.

## A02

**One definition per requirement** · Evidence and scope · L2, L4, L5, L7, L13, L15, L22, L61, L68, L72, L73

**Control** — Use an independently specified expected outcome for one real request. Match current rule IDs to tests and mandatory checks.

**Change one condition** — Remove a rule, keep its old name but weaken the assertion, copy expectations from the planner, or substitute the wrong revision.

**Required observation** — The affected check loses qualified status. Retire a rule only with its replacement or dated superseding decision. Compare observable outcomes, not wording alone.

## A03

**Changing code cannot erase its test** · Evidence and scope · L3, L23, L37, L54, L88, L173

**Control** — Qualify a reviewed tree and evaluate the same protected cases on its exact candidate.

**Change one condition** — Swap the candidate, remove a case, silently change expected output, or bypass protected landing.

**Required observation** — Deny promotion of the changed tree until the applicable checks hold. A routine source fix need not rewrite the oracle. Use current review rules only.

## A04

**One fault per negative control** · Evidence and scope · L6, L8, L48, L166, L167

**Control** — Run the intended command on the correct OS with a valid seed. Confirm that the target assertion executed.

**Change one condition** — Introduce one fault, then independently remove a prerequisite, select zero tests or mask the fault with another rule.

**Required observation** — Only the named failure counts as caught. Distinguish zero tests, invalid setup and unrelated failures. A surviving change fails the suite.

## A05

**Evidence before claims** · Evidence and scope · L9, L12, L21, L49, L58, L60, L65, L79, L81, L110, L199

**Control** — Compare the exact requested action, revision, machine, log, output and selected pin to the claim.

**Change one condition** — Substitute an old run, indirect dependency, help command, guessed cause or elapsed time, or a different machine.

**Required observation** — Mark the unsupported claim unknown. A claim of a block needs the attempted command and its refusal. Show installed and proposed versions separately.

## A06

**Finish the requested scope** · Evidence and scope · L17, L30, L59, L70, L77, L89, L92, L106, L107, L109, L149, L210

**Control** — Enumerate applicable cases before a candidate run. Run independent cheap checks together and record all results.

**Change one condition** — Fix one fault while another independent seeded failure remains, skip a required case or add unrelated work.

**Required observation** — No promotion with a known applicable red or unmeasured mandatory case. Report all independent failures and blocked dependents together. Do not rerun successful unrelated work.

## A07

**Qualify without a named product** · Evidence and scope · L29, L104, L146

**Control** — Use the real standard generator, packaged launcher and engine on a small buildable repository with matching capabilities.

**Change one condition** — Break a named product unrelated to the fixture. Separately remove fixture packaging or a required test.

**Required observation** — The product error blocks that product only. Missing capability evidence blocks the shared candidate. A green core suite cannot mark a product shipped.

## A08

**Host facts have a scope** · Evidence and scope · L14, L32, L56, L78, L80

**Control** — Use the intended non-elevated identity and the real environment of the selected runner. Observe access and availability only.

**Change one condition** — Use a stale host, different account, interactive environment or denied directory.

**Required observation** — Report the specific failing prerequisite for that host. Never infer a general outage or require the other machine. Do not log secrets.

## B01

**One managed entry** · Managed entry and generation · L11, L33, L35, L141, L169, L205, L206

**Control** — Unpack the actual RightKit package and locate the exact managed RustRight binary and floor via its production lookup.

**Change one condition** — Change a pin, path, digest or home, use an old shim, or require a retired receipt.

**Required observation** — One match executes the selected binary. All incompatible routes fail before work. Verify identities from the launched process. No fallback or host-specific trust copy.

**Related mutation IDs** — floor-not-required / floor-program-not-checked / result-does-not-name-the-gate / lane-per-home

## B02

**Generate and compare the whole plan** · Managed entry and generation · L41, L47, L146, L154, L190, L207

**Control** — Discover capabilities from tracked manifests plus product declarations. Generate twice in a clean checkout and compare canonical plan and exported files.

**Change one condition** — Delete the floor, drift a workflow, drop an app-specific required action, or introduce a second build route.

**Required observation** — Second render is identical. Any unaccounted difference blocks before execution and names the exact field. Run this comparison on every managed repository.

**Related mutation IDs** — floor-not-required / floor-given-its-own-scope / standard-other-workflows-may-compile

## B03

**Route by capability** · Managed entry and generation · L159, L171, L178, L180

**Control** — Exercise Go plus TS, JS only, Rust only and mixed projects through the same installed parser and generated configuration.

**Change one condition** — Require Cargo in a Go-only project, omit relevant nested Rust, assume a standard row has an inline command, or offer only a JSON parse.

**Required observation** — Valid shapes reach a real command for each declared capability. Wrong shapes fail before work with the field and reason. No per-app switch.

**Related mutation IDs** — standard-rust-rules-on-every-repository / standard-lock-asked-of-every-workspace / standard-members-not-followed / standard-files-of-other-cargo-roots-taken

## B04

**Upgrade without circular admission** · Managed entry and generation · L1, L99, L178

**Control** — Qualify the unpacked replacement through the isolated candidate route with its own supported parser. Existing installation stays untouched.

**Change one condition** — Have the older parser refuse the valid new shape. Separately give the candidate a malformed declaration.

**Required observation** — Old parser cannot veto the isolated proof. Bad candidate cannot replace the pin. Only matched, qualified bits become installable.

## B05

**One invocation contract** · Managed entry and generation · L31, L40, L57, L82, L103, L170

**Control** — Run the packaged caller with `preflight`, `compile`, `ci` and `ci-only` on real nested manifests. Verify the resolved repository, commit and scope.

**Change one condition** — Use nonexistent SHA, duplicate selector, wrong cwd, unsupported option, malformed path or obsolete public stage.

**Required observation** — No job on invalid input. Accepted commands use the requested scope exactly once. Release-only operations stay internal. Capture argv on both hosts.

**Related mutation IDs** — older-commit-served-from-store / other-system-kept / any-systems-taken

## B06

**No alternative build route** · Managed entry and generation · L36, L40, L41, L139, L147, L163, L175

**Control** — Walk supported package scripts, wrappers, workflow actions and release commands to the real process tree.

**Change one condition** — Chain a disallowed compiler, spawn it indirectly during a test, set a private target or point one home at another wrapper.

**Required observation** — Refuse outside the owning lane before the compiler starts. Verify normal compiler invocation still succeeds. No downgrade to advice.

**Related mutation IDs** — tests-may-compile / tests-may-compile-rust / native-stand-ins-call-each-other / cargo-global-flags-unread / step-sets-its-own-target / standard-other-workflows-may-compile / unnamed-calls-not-held-to-the-profile / cargo-clean-allowed

## B07

**Language-specific lock proof** · Managed entry and generation · L200

**Control** — Resolve a valid complete lock offline. Add a local workspace member and dependency without changing the lock. Refresh through the supported maintenance route.

**Change one condition** — Try the stale lock, a no-deps metadata command, a missing check and each omitted manifest input, also after a warm hit.

**Required observation** — Before any compile, fail for stale resolution or declaration drift. Refresh restores pass and leaves source alone. Check every discovered workspace, never infer membership from existing rows.

**Related mutation IDs** — standard-path-dependencies-not-followed / standard-members-not-followed

## C01

**Pinned standard before app code** · Standard and preflight · L7, L36, L105, L154, L190

**Control** — Run the real pinned standard on the chosen tree before app-supplied steps, then preflight once per request.

**Change one condition** — Delete or alter the floor, reuse a verdict across pins, or fail an independent check.

**Required observation** — No untrusted work before the floor and zero build, package or dispatch on red. One preflight result per request with reused rows distinguished.

**Related mutation IDs** — ci-started-on-red / floor-not-required / floor-given-its-own-scope / floor-program-not-checked / floor-pass-kept-across-pins

## C02

**All static failures on first request** · Standard and preflight · L6, L59, L60, L83, L93, L105, L155, L158, L161, L192

**Control** — Enumerate required tools, manifests, native libraries, flags, versions, pinned dependencies and workflow availability for the selected route.

**Change one condition** — Individually remove an extractor, GTK, plugin, valid metadata or dispatch permission. Then combine independent faults.

**Required observation** — List every applicable cheap failure before spending a compile. Irrelevant release credentials or unrelated tools cannot block a check. Do not recreate retired message rules.

**Related mutation IDs** — ci-started-without-being-startable / missing-programs-found-when-their-turn-comes / cargo-plugins-not-looked-up / package-programs-asked-of-every-request

## C03

**Precise rule exceptions** · Standard and preflight · L44, L132, L181, L183

**Control** — Accept diagnostic text, a permitted dependency and the exact reviewed build-script digest. Read real syntax, including mixed lines.

**Change one condition** — Add an actual path lookup beside a comment, change one byte of the reviewed script, or enable a forbidden release feature.

**Required observation** — Report the intended rule only on the offending behavior. No global exception by filename or repository. Measure rebuild cost separately.

**Related mutation IDs** — standard-git-run-by-a-build-script-allowed / standard-b1-any-file-ending-build-rs / standard-own-build-script-variables-flagged / standard-documents-and-tests-held-to-r3 / standard-unreviewed-identity / standard-target-variable-hides-lookup

## C04

**Declare real reads and writes** · Standard and preflight · L33, L137, L138, L157, L162

**Control** — Discover path dependencies, includes, watched files, variables, generated frontend and sidecars. Keep unchanged unrelated inputs as controls.

**Change one condition** — Remove each true dependency, set a forbidden target path or conceal whole-repo reads behind a single workspace.

**Required observation** — Fail a provably unsound declaration before work. A changed input reruns only its dependents. Conservative broad reads need explicit evidence where narrowing is unsafe.

**Related mutation IDs** — a-steps-reads-ignored / standard-path-dependencies-not-followed / standard-included-files-not-in-reads / standard-missing-watched-path-allowed / standard-undeclared-variables-allowed / standard-frontend-nothing-makes-allowed / standard-sidecars-may-be-missing / standard-target-release-allowed / standard-watched-constants-not-read

## C05

**One pin installer** · Standard and preflight · L150, L193

**Control** — Start two consumers against the same missing allowed toolchain in an isolated qualification environment.

**Change one condition** — Overlap downloads and interrupt the first installation. Separately disable installation.

**Required observation** — One valid install shared, never a partial one. Explicit refusal if disabled. No implicit network access inside a build step.

**Related mutation IDs** — steps-may-download-a-toolchain / pinned-toolchain-installed-by-each-asker / install-asked-with-installing-off

## C06

**Setup owns its products** · Standard and preflight · L121, L127, L129, L138, L164, L165, L194

**Control** — Build from the exact Git copy with HEAD and tags and a frontend above its crate. Resolve an absent child below a valid alias.

**Change one condition** — Remove or alter a product, keep only a marker, redirect through an escaping alias, write tracked source or change a watched ref.

**Required observation** — Only owned products inside the allowed root count. Detect missing or changed bytes, reject escape, and re-evaluate the affected plan after setup.

**Related mutation IDs** — copy-git-a-link-file / copy-without-tags / setup-products-not-kept / setup-may-change-the-commit / setup-output-missing-passes / setup-file-known-by-its-stamp / setup-outputs-may-not-climb / setup-outputs-may-leave-the-repository / setup-without-outputs-taken-on-its-mark / a-path-not-made-yet-is-not-resolved

## C07

**Stage-specific policy** · Standard and preflight · L34, L45, L47, L78, L79, L101, L102

**Control** — Request a local native compile with no release environment, then request the applicable internal release path.

**Change one condition** — Ask for foreign targets, lack required release capabilities, or label ordinary tests as required journeys.

**Required observation** — Native compile stays independent of release-only prerequisites. Unsupported release or missing required lane fails before its expensive work.

**Related mutation IDs** — other-system-kept / any-systems-taken / package-programs-asked-of-every-request

## D01

**One commit per request** · Inputs, reuse and outputs · L31, L53, L83, L109, L168

**Control** — Select an exact commit, record tree and immutable input identities. Start in a clean checkout with no remote tracking branch.

**Change one condition** — Move HEAD, edit tracked source mid-run, switch base, inject unrelated files or rely on absent origin/main for a waiver.

**Required observation** — The original selection is built or the request fails. No result crosses revisions. The user checkout stays untouched and no waiver silently becomes valid.

**Related mutation IDs** — an-edited-file-taken-as-the-commits / step-may-edit-the-commit / head-may-move / older-commit-served-from-store / untracked-files-survive-a-move / setup-may-change-the-commit

## D02

**Stable reuse across repeats** · Inputs, reuse and outputs · L11, L26, L84, L86, L94, L95, L119, L126, L130

**Control** — Run cold then identical warm then through the second qualified installation. Keep effective inputs equal.

**Change one condition** — Change timestamps, run IDs, dSYM links, unrelated package commands or gate paths. Then change a real build input.

**Required observation** — Zero duplicate compatible builds, test work or preflight programs on a true hit. Real changes rerun their dependents. A legitimate miss recomputes without a blanket divergence stop.

**Related mutation IDs** — environment / identical-request-runs-cargo / cargo-links-unread / package-commands-key-the-tests / timings-report-stamped / compiler-note-stamped / gates-own-cargo-block-in-the-keys

## D03

**Tool identity is an input** · Inputs, reuse and outputs · L81, L132, L134, L152, L160

**Control** — Record selected profile, flags, toolchain, linker, compiler and relevant machine configuration in the plan.

**Change one condition** — Replace an executable at the same path, change nested Cargo config, or fail a fingerprint read.

**Required observation** — Invalidate affected keys or refuse unknown identity. A gate-owned path change alone cannot force a rebuild. Report the changed input.

**Related mutation IDs** — failed-probe-keys-a-step / compiler-not-in-the-keys / toolchain-file-not-in-the-keys / fingerprints-checked-at-the-root-only / a-context-that-could-not-be-made-is-used / machine-cargo-not-in-the-keys / gates-own-cargo-block-in-the-keys / any-profile-built / standard-release-table-not-required

## D04

**Minimal invalidation** · Inputs, reuse and outputs · L118, L125, L126, L137, L157, L176

**Control** — Seed two independent workspaces and a downstream consumer. Edit one owned input or product at a time.

**Change one condition** — Let a check edit a file or a later step overwrite a producer output. Edit packaging without touching tests.

**Required observation** — Identify the offending writer, revoke invalid outputs and only dependent hits. Do not rerun the entire suite to find the editor.

**Related mutation IDs** — per-file-key / check-edits / checks-run-again-to-name-the-editor / rewritten-output-keeps-its-record / sample-rebuilds-every-crate / one-product-voids-every-step / package-commands-key-the-tests / a-steps-reads-ignored

## D05

**Compatible units compiled once** · Inputs, reuse and outputs · L24, L67, L71, L86, L128, L131, L139

**Control** — Use two workspaces sharing a crate and a separate feature variant. Record actual compiler unit identities through compile, tests and internal packaging.

**Change one condition** — Split compatible units per package, move intermediates per app, force a rebuild in QA or reuse an incompatible feature variant.

**Required observation** — One machine-wide intermediate directory, distinct final outputs, zero avoidable duplicate units. Distinct target, feature or profile explains each legitimate split.

**Related mutation IDs** — build-folder-not-shared / two-compiles-at-once / sample-rebuilds-every-crate / one-pass-does-not-lint / one-pass-not-in-the-keys

## D06

**Save and restore the real cache** · Inputs, reuse and outputs · L133, L135, L136, L142, L144, L145, L189

**Control** — On a fresh runner save A. Restore A and change one input to B. A third runner must restore B from the active locations.

**Change one condition** — Use retired folders, turn off the language cache, restore a stale exact key or omit save after a change.

**Required observation** — Log restored key, bytes, and actual fresh/compiled units. A stale lookup cannot count as reuse. Report Go benefit only if measured.

**Related mutation IDs** — build-folder-not-shared

## D07

**Bound repeated helper work** · Inputs, reuse and outputs · L25, L28, L87, L196, L197

**Control** — Replay identical and edited commits at two project sizes with the same process tracing. Include the 38-edit history if available.

**Change one condition** — Reintroduce a Git query per path, duplicate tool discovery or repeated immutable lookups.

**Required observation** — Verify one batched tree read per revision where needed and no per-file Git fan-out. Separate unavoidable calls by purpose. Elapsed time alone cannot pass this test.

## D08

**Trim only what is idle** · Inputs, reuse and outputs · L120, L151, L195, L203

**Control** — Hit a shared checkout, expire the last private output, retain an idle control, trim, and repeat after a failed harness exit.

**Change one condition** — Cancel during trim or queue a job while cleanup owns the lock.

**Required observation** — Active data survives. Idle eligible data and temporary harness folders go. The waiting job proceeds once. No uncontrolled purge.

**Related mutation IDs** — trim-by-last-write / trim-while-a-job-waits / unreadable-queue-is-trimmed / job-does-not-wait-for-trim / trim-active-checkout

## E01

**One compile owner per host** · Scheduling and limits · L24, L27, L66, L67, L69, L71, L112, L128

**Control** — Start real work in two repositories and two gate homes on one host. Capture lease intervals and Cargo process ancestry.

**Change one condition** — Request another compile while the first holds the machine build directory. Also run independent checks.

**Required observation** — At most one compile workload at once. Cargo parallelizes internally. A child cargo process is not a second lease. Independent eligible checks make progress.

**Related mutation IDs** — two-compiles-at-once / same-workspace-overlaps / lane-per-home

## E02

**Queue later work exactly once** · Scheduling and limits · L69, L74, L75, L77, L96, L112, L122

**Control** — Hold commit A, queue B, check C, reconnect to B and then release A. Exercise an identical overlap separately.

**Change one condition** — Replace the queue with a blanket refusal or a fixed window, remove a waiting job, or duplicate a submission.

**Required observation** — B is visible and runs once at the first eligible handoff. Identical overlapping requests follow the explicit overlap rule. Account for the whole ready-to-start interval.

**Related mutation IDs** — overlap-is-queued / second-request-refused-during-class-a / unqueued-job-given-an-id / second-commit-refused / startup-drops-waiting-requests / waiting-requests-keep-their-places

## E03

**Tests release compile capacity** · Scheduling and limits · L50, L51, L52, L55, L66, L74, L139

**Control** — Run prebuilt tests while another repo compiles. Isolate exclusive QA resources from unrelated work.

**Change one condition** — Attempt a hidden recompile, Tauri rebuild or broad host hold. Start a helper that would mutate a QA snapshot.

**Required observation** — Test runtime owns no compile lane. Prohibit hidden compilation and contamination of protected QA data. No global wait for unrelated checks or compiles.

**Related mutation IDs** — tests-hold-the-broker / tests-may-compile / tests-may-compile-rust / rustdoc-needs-no-lease / go-links-without-a-lease

## E04

**Parallel checks within measured limits** · Scheduling and limits · L67, L87, L123, L124, L125, L140

**Control** — Schedule two ready independent checks and one dependent check with known capacity. Sample core share, memory and disk.

**Change one condition** — Exceed the native host policy, starve a ready check, cancel a child or exhaust a resource.

**Required observation** — Ready checks overlap when capacity permits. Unsafe work never starts. Cancellation restores capacity. Record actual peak and reason for any wait.

**Related mutation IDs** — full-share-on-the-dell-and-mac / cloud-held-to-80 / file-limit-not-handed-on / memory-not-checked-beside-tests / job-started-with-the-disk-under-the-floor / any-actions-runner-takes-every-core / wsl-takes-every-core / tests-run-on-every-core / check-batches-one-after-another

## E05

**Deadline spans the full request** · Scheduling and limits · L20, L69, L87, L96, L109, L112, L145, L177, L191

**Control** — Record a monotonic start, estimate from comparable runs and apply the same remaining budget to setup, waiting, work and cleanup.

**Change one condition** — Spend most of the budget before scheduling. Request a longer step timeout or remove a hosted job cap.

**Required observation** — No extension on reconnect. Expired work cannot start. Reject a known over-limit request without the required override. Separate hosted placement time. No invented two-second limit.

**Related mutation IDs** — timed-out-request-cannot-be-observed / deadline-not-in-step-cap / queued-job-outlives-deadline / a-job-without-a-native-limit-started

## F01

**A busy service is still alive** · Job lifecycle · L19, L20, L38, L100, L111

**Control** — Exercise a busy service with many historical records and a stale marker with no live owner.

**Change one condition** — Hold a real lock with a corrupt marker. Then kill the verified owner and try again.

**Required observation** — Never assume idle from a read error or busy from an unrelated shell. Recover after verified owner death without reboot. Identify the bad record.

**Related mutation IDs** — live-runner-read-as-dead / dying-runner-read-as-handed-back / ci-refuses-what-a-killed-run-left / unreadable-lane-is-idle / unreadable-running-lane-is-idle / marker-without-identity-is-idle / unreadable-test-record-never-set-aside / unreadable-test-record-set-aside-while-its-runner-holds-it / fresh-unreadable-record-set-aside / unreadable-running-record-never-set-aside

## F02

**A job ID always resolves** · Job lifecycle · L98, L113, L114, L115, L179, L214

**Control** — Read the returned ID continuously during queue creation, handoff and terminal replacement on Windows and macOS.

**Change one condition** — Pause at each write, overlap Windows readers with replacement, write success before releasing the lock, or lose the runner.

**Required observation** — No unknown interval. Exactly one final result after owner release. Both the reader and replacement must succeed. Forced write failures are explicit errors.

**Related mutation IDs** — ci-answers-before-the-runner-lets-go / wait-answers-before-the-runner-lets-go / ids-made-in-one-clock-tick / one-failed-read-is-a-missing-file / a-started-job-read-as-unknown / queue-file-removed-without-a-running-file / running-file-removed-without-a-result / ci-json-answers-before-the-jobs-end

## F03

**Crash-safe ownership** · Job lifecycle · L19, L98, L116, L117, L124, L148, L172, L203

**Control** — Start a child, interrupt the owner, then submit an ordinary job. Include reboot identity and PID reuse cases in isolated tests.

**Change one condition** — Fail terminal persistence, leak a descriptor, cancel during trim, or present an unrelated process with the old PID.

**Required observation** — No stranded lock or orphan. No signal to an unrelated process. Waiting work recovers, or identifies a live owner and waits safely. Preserve cancellation reason.

**Related mutation IDs** — cancel-ignored / result-read-before-the-lock / ci-refuses-what-a-killed-run-left / ci-leaves-the-queue-of-a-killed-run / cancelled-job-still-started / recovery-discards-state / runner-leftovers-not-ended / group-ended-whatever-the-boot / group-ended-whoever-leads-it / a-lease-taken-by-a-reused-process-id

## F04

**Host containment** · Job lifecycle · L50, L51, L52, L55, L59, L85

**Control** — Observe the native process tree for a normal, failed and cancelled run. Use a separate QA data directory and a Windows window-event observer.

**Change one condition** — Start a child through an alternate shell, inherit a handle or access another run’s protected data.

**Required observation** — No visible console, no escaped child and no write into another run. A noninteractive runner alone cannot establish interactive window behavior.

## G01

**Real tool invocation shapes** · Actual tool execution · L31, L57, L147, L149, L153, L163, L175

**Control** — Run native Cargo including clippy, doctest, a wide Windows dependency graph, response files and different cwd and manifest roots.

**Change one condition** — Put a disallowed compile behind a wrapper or chain. Break response-file parsing or route two wrappers into each other.

**Required observation** — Correct compilation reaches the single owning lane. Illegal invocation is refused before execution. Record the resolved tool and actual command, including long forms.

**Related mutation IDs** — stand-in / native-tool-without-a-lease / native-stand-ins-not-first-on-the-path / native-stand-ins-call-each-other / response-files-not-read / cargo-global-flags-unread / rustdoc-not-behind-standin / rustdoc-needs-no-lease / a-doctest-compile-is-handed-to-rustdoc / a-response-file-taken-for-a-program / the-tool-chosen-from-the-words-not-the-file / unnamed-calls-not-held-to-the-profile

## G02

**Tests must actually run** · Actual tool execution · L45, L47, L48, L90, L91, L97, L139, L171, L201

**Control** — Give each required language a passing test with a known observation. Run through the managed route before packaging.

**Change one condition** — Fail only a Go test, select zero required tests, omit journeys, replace a web test by JSON parsing, or attempt a runtime Rust compile.

**Required observation** — Expected count and named observation are present. Any failure prevents pass through CLI, service, stored result and consumer. Go-only needs no invented Rust step.

**Related mutation IDs** — tests-may-compile / tests-may-compile-rust / standard-tests-step-not-asked / standard-empty-tests-taken-as-missing

## G03

**Lint equivalence before merging passes** · Actual tool execution · L57, L71, L90, L97, L105

**Control** — Use a workspace with examples, tests, bench, lib and a required final executable. Observe both existing and consolidated execution.

**Change one condition** — Plant one lint per supported target and omit a target in the consolidated path.

**Required observation** — The same named lint fails on each path and the control produces all required artifacts. Retain a necessary separate invocation when equivalence fails.

**Related mutation IDs** — one-pass-does-not-lint / one-pass-not-in-the-keys / one-pass-any-value

## H01

**Real producer and consumer agree** · Result and release admission · L29, L31, L40, L42, L170, L186, L206

**Control** — Use the actual packaged Windows recipe and real gate stored reply for the selected compile. Repeat on a warm run.

**Change one condition** — Return a weaker stage or remove the stage alias conversion, change the pin or use a disallowed binary location.

**Required observation** — A verified build is accepted for compile. Preflight alone is insufficient. Package remains stronger. No fabricated reply or bypass via injected dependencies.

## H02

**Only successful required steps count** · Result and release admission · L29, L45, L48, L98, L113, L176, L188, L201

**Control** — Produce valid package bytes. On the same selected inputs rerun a required test with no file output and observe success then failure.

**Change one condition** — Keep the archive unchanged and make the required result failed, missing, cancelled, stale, skipped or still running. Include a test with a file too.

**Required observation** — Only a complete compatible set of passing required outcomes authorizes the archive. Failed or pending revalidation revokes prior eligibility. Check stored, consumer and upload admission separately.

**Related mutation IDs** — unfinished-step-keeps-its-mark / failed-compile-keeps-its-mark / ci-answers-before-the-runner-lets-go / running-file-removed-without-a-result / ci-json-answers-before-the-jobs-end / stored-passes-a-commit-never-packaged / a-test-steps-stored-output-is-not-checked

## H03

**Bind outputs to the producer** · Result and release admission · L42, L118, L165, L176, L187, L194, L208

**Control** — Build and read a package cold and warm. Match repository, commit, tree, workspace, producer, resolved path and SHA-256.

**Change one condition** — Change bytes preserving stamp and size, substitute another workspace, rewrite later, omit the target or repack the archive.

**Required observation** — Reject the altered result and every affected downstream consumer. A warm hit yields the same verified file. Read-only admission must never rebuild or repack.

**Related mutation IDs** — products-checked-by-stamp-only / changed-output-served / stored-outputs-reused-from-another-build / any-build-of-the-step-reused / rewritten-output-keeps-its-record / stored-output-mode-ignored / output-links-dropped / a-cached-workspace-names-no-package / a-built-step-names-no-digests / stored-passes-a-commit-never-packaged

## H04

**Selectors cannot widen scope** · Result and release admission · L82, L103, L170, L204

**Control** — Read one existing workspace after a green build. Check its executable digest and an explicitly supported full-scope request.

**Change one condition** — Pass an unknown, blank or repeated workspace value after success, or request scoped CI where unsupported.

**Required observation** — Invalid stored selectors return usage failure with no usable result. The valid request returns only the selected identity. Zero matches is never a pass.

## H05

**Admission before publication** · Result and release admission · L34, L43, L44, L46, L47, L88, L169, L187, L188, L208

**Control** — Carry one qualified artifact through the actual public and private admission paths to the final build-free upload check without sending anything.

**Change one condition** — Remove the admission record, substitute unsigned or altered bytes, change release provider, omit scanning or request a provider the route cannot handle.

**Required observation** — Refuse before upload. Preserve legitimate signing transformations with explicit input/output hashes and verify the final artifact. No app-specific uploader can independently turn a red into a pass.

## I01

**Explicit CI only** · CI and promotion · L141, L161, L174, L182, L190, L198

**Control** — Generate the workflow and invoke all four routes. Capture the selected revision, preflight record, broker jobs, direct QA and GitHub requests.

**Change one condition** — Introduce push or pull-request activation, private CI, a stale interim exception or a missing workflow.

**Required observation** — No automatic start or duplicate dispatch. Require verified public visibility and successful preflight for both CI routes. Require successful local work for `ci`. For `ci-only`, reject any local compile, broker job or direct QA. Count only the matching hosted conclusion as a pass.

**Related mutation IDs** — ci-started-on-red / private-repository-given-ci / ci-sent-twice / ci-started-without-being-startable / standard-other-workflows-may-compile / ci-workflow-any-name / standard-unreviewed-workflow

## I02

**Dispatch is not success** · CI and promotion · L10, L29, L174, L191, L209, L211

**Control** — Bind one CI request to the exact repository, workflow, head, run, attempt and required native jobs.

**Change one condition** — Substitute a queued, cancelled, skipped-required, stale or unrelated green run. Disconnect and reconnect before completion.

**Required observation** — Only the bound successful result counts. A request never dispatches twice. A different candidate cannot clear an earlier red. Report the exact installable pair or withhold it.

**Related mutation IDs** — ci-sent-twice / ci-ref-any-text / ci-takes-unknown-keys / a-run-name-without-the-request-id / a-job-without-a-native-limit-started

## I03

**Plan equals execution** · CI and promotion · L6, L89, L90, L97, L184, L185

**Control** — Render final platform argv once, including target and profile. Compare plan with the four retained reports and run selection after a planner edit.

**Change one condition** — Change one semantic flag, omit a report, duplicate a unit or make a globally relevant edit with no valid qualification path.

**Required observation** — Exact matches pass. Every altered command fails with its diff. Unknown scope cannot self-certify an empty run. Include the planner’s own qualifying path.

## I04

**Promote only identical tested bytes** · CI and promotion · L1, L9, L10, L29, L35, L104, L146, L173, L205, L206, L209, L211, L212

**Control** — Use a single candidate package with per-OS engine hashes and floor. Exercise the unpacked package on Windows and macOS in CI.

**Change one condition** — Replace one binary, change the package, skip the required native route, or present a green diagnostic revision instead of the failing main.

**Required observation** — Withhold install recommendation until all required proofs identify the same intended inputs and actual artifacts. Physical rollout follows. Do not require any named product to qualify the shared tool.

## J01

**Diagnose the first failing step** · Timing and diagnostics · L8, L21, L38, L58, L59, L98, L111, L143, L199, L201, L202, L212, L213

**Control** — Hold a step after successful preflight, observe progress while running, and then fail with a known reason. Exercise the unpacked CLI and JSON modes.

**Change one condition** — Suppress stderr, truncate a record, fail after cached checks, or replace the terminal reason with a generic message.

**Required observation** — Observe request and stage before completion. Final failure includes step, exit, bounded safe reason and log reference. Unknown cause stays unknown. Preserve parseable JSON.

**Related mutation IDs** — running-file-removed-without-a-result / refused-list-problems-not-printed / timed-out-request-cannot-be-observed / windows-reasons-unread / anomaly-not-logged / ci-plain-answer-counts-no-checks / third-command-silent-about-ci

## J02

**Separate waiting from work** · Timing and diagnostics · L20, L21, L24, L25, L27, L28, L87, L96, L140, L143, L144, L156, L177, L196, L197, L212

**Control** — Record monotonic phase intervals, waiting reasons, lease ownership, process ancestry, actual invocations and reuse on equivalent warm and cold inputs.

**Change one condition** — Overlap checks, insert a queue delay, remove one span or confuse a compiler child with a second lease.

**Required observation** — Elapsed wall time reconciles by interval union with explicit uncovered time. Distinguish hosted placement, setup, ready wait, compile, tests and finalization. No attribution from an unexplained gap.
