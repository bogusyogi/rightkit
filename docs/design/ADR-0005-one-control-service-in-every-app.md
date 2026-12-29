# ADR-0005: One build; QA drives the shipped app on real data, unlocked by an owner pass

> **Superseded direction, 2026-12-21.** Adrian set a new QA architecture in [SUITE-QA-ARCHITECTURE.md](SUITE-QA-ARCHITECTURE.md). It replaces this record. The owner pass is dropped: mint none and ask for none (Adrian, 2026-12-27). Start no work from this record; an app is driven through its `<app>-dev` entry ([RUNNING-JOURNEYS.md](../RUNNING-JOURNEYS.md)).

- **Status:** superseded 2026-12-21. Was: accepted, revision 7 (Linux, K9, 2026-12-09); revision 6. Adrian, 2026-12-04 (rightpass chat, 09:25Z): "that doesn't need approval, that was already decided and closed. what makes you think it's open? HR, pulse, cr would've already built their qa etc on the new design." Recorded 2026-12-04 (bogusyogi/rightkit#2053). Was: proposed, revision 6, 2026-11-30 (the phone is out of the door; see "Revision 6"). Was: revision 5, 2026-11-30. Revision 4 was reviewed adversarially by the RR chat over 31 messages
  (`D:\scratch\rr-debate-2026-11-30\`); revision 5 records what that review changed. Adrian's go: see Status.
- **Decision authority:** Adrian.
- **Tracks:** fix-list items 8, 12 and O1; bogusyogi/rightkit#1514; bogusyogi/pulse#645.
- **Earlier revisions:** 1 and 2 (a QA library loaded by a hook) and 3 (three grant levels with an in-app prompt) are
  withdrawn. The revision 3 review is `docs/design/ADR-0005-review-rev3.md` (copied from scratch in this commit). Its
  findings C1 to C5 and H1 to H8 are answered in "Review findings answered" below.

## Revision 7: the owner door on Linux

Adrian, 2026-12-09 (ruling K9, bogusyogi/orthic OWNER-DECISIONS.md), asked whether to allow WebDriver on Linux: "No
what are you saying? I meant the owner key can be set as env variable, without ir, just like mac and win, the thing is
useless". How the variable's key is checked was left to the builder; the proposal is on bogusyogi/orthic#36.

- **Apps are driven on Linux through the same owner door.** No WebDriver, no accessibility-tree driver, no second build.
  `rightkit-control` 0.6.4 hosts `control-<app>-owner` on Linux under the rule of revision 6, and drives the WebKitGTK
  view as the Mac door drives WKWebView.
- **The Linux owner key** is a P-256 key whose private half exists only in the owner's environment variable
  `RIGHTKIT_OWNER_KEY` on the machine or cloud environment that runs QA. Linux has no security chip, so this is the one
  owner key that is a copyable secret; the variable is the owner's to set and to remove. Its public half is in
  `OWNER_KEYS` beside the Dell and Mac keys.
- **The pass, the files and the check do not change.** `rightkit-qa` signs an ordinary pass (one day, this machine id from
  `/etc/machine-id`, this user id, the app) into `~/.config/RightKit/owner-pass`; the app verifies it as on the other two
  systems and again on every order. The app is started without the variable and reads no variable of that name.
- **What is lost, said plainly:** anyone who copies the variable's value can mint a pass for any Linux machine they control
  and drive their own copy of an app there, until a release ships a new public half. That is the trade K9 makes; a pass
  copied without the key still opens nothing on another machine or account, and expires in a day.

## Revision 6: the phone and Pulse are out of the door

Adrian, 2026-11-30, on being told the pass is signed by his phone through Pulse: "what? so the tool is linked to pulse
and that needs my pone? what the fuck kinda stupid process is this?" Where revision 5 below disagrees with this list,
this list is the decision.

- **The owner pass is one small signed record for one machine and one OS account** (machine id hash, account id, apps,
  expiry). It is signed by a P-256 key that `rightkit-qa` makes once inside the computer's security chip (on Windows the
  Microsoft Platform Crypto Provider), where it cannot be copied out. The public half is compiled into the two door
  files, which check it with `ring` as before. No phone, no Pulse, no elevated service, no enrolment, no step for the
  owner. The key is never a plain file: a file can be copied by any program running as the owner, and a copy opens the
  door on every customer's machine until every app ships a new key (the RR chat's point, taken).
- **First check of the step, before any other code:** make the key in the chip without elevation, sign one value, verify
  it. Not tried yet. If the chip refuses, the fallback is a non-exportable key in the Windows software key store.
- **Anything running as the owner on his computers can mint a pass, and that is accepted.** His agents run QA there
  already. The pass has one job: a customer's copy of the app cannot be driven, because no pass for that machine exists
  and the customer cannot sign one.
- **QA of HeardRight and CodeRight no longer depends on Pulse.** Revision 5 made all three apps wait on Pulse's phone
  link, which has no journey, and on a new Pulse build no journey had checked.
- **Two crates change, not four:** `rightkit-control` and `rightkit-qa`. `rightkit-owner-approvals` and
  `rightkit-device-link-core` are untouched.
- **Unchanged from revision 5:** one build; two endpoints; eyes and hands only; the owner endpoint bound only in a
  session the QA runner launched, after the pass verifies; the pass check is two files that depend on no RightKit
  crate and are judge files; compiled out on the Mac until the Mac's stage; enforcement rules EN1 to EN7 (`packages/release/enforcement.mjs`; named EN so they do not collide with GATE-CONTRACT section 6, E1 to E21).
- **What is lost, said plainly:** nothing only the owner holds signs the rules. A change to a rule, to the list of
  approved tests or to the journey list takes his typed words in a chat, quoted with the message id, and is read by a
  chat that did not write it; the files' hash is printed in every verdict. That catches a change. It does not block one.

## Revision 5: what the review changed

The plan that carries this decision is `D:\scratch\gate-broker-ssot\plans\2026-11-30-loop-exit-plan.md` (draft 5,
stage 1 and stage J). Where a section below disagrees with this list, this list is the decision.

- **No stopgap and no interim build.** Adrian, 2026-11-30: "neither, i want it gone completely. temp solution leads to
  temporary garbage in the codebase". Every line below that keeps `qa-native` until journeys pass is withdrawn.
- **The owner pass is signed by Adrian's phone**, not by a licence key. It is the whole record of one phone approval
  (the fields the phone hashed and its P-256 signature), verified offline against a compiled key list. A key file on
  disk is one an agent running as him can use; the phone's key is not, and the phone hashes what it shows. The
  `rightkit-license` and Ed25519 wording below is withdrawn.
- **The pass check is two files** in `rightkit-control`: the key list, the framing and hashes, the signature check
  (calling `ring` directly), the bind of the owner endpoint, and the reads of machine, account and time. They depend
  on no RightKit crate and are judge files, compared byte for byte by Class A. So no crate an agent can publish opens
  the door.
- **Two endpoints.** Public `control-<app>`: the app's declared product commands and a busy flag. Owner
  `control-<app>-owner`: eyes (`dom`, `ax`, `screenshot`) and hands (pointer, key, type, wait, viewport, lease). No
  script, no command order, no invoke, no private command. Bound only in a session the QA runner launched, after the
  pass verifies. Compiled out on the Mac until the Mac's stage.
- **The pass is bound to a machine and an OS account, not to a build, for 180 days.** No revocation in shipped apps.
- **Minting needs a Pulse that keeps the signed record.** The installed Pulse drops the signature after checking it
  (`rightkit-device-link-core` `chat_confirm.rs` `status_for`). Four crates change: `rightkit-owner-approvals`,
  `rightkit-device-link-core`, `rightkit-control`, `rightkit-qa`.
- **Found by the review, not known at revision 4:** the phone's approval key is enrolled on neither of Adrian's
  computers and the Dell has no Pulse admin service (read 2026-11-30). Enrolment is the first act of the exit.
- **The spike is withdrawn.** Nothing is built to find out. The evidence sheet is written before the first run.
- **Enforcement** (rules EN1 to EN7, each with a planted case) and the journey list he signs are in the plan, stage 1.6.
- **What customers are told:** one paragraph in each app's product documentation: the app can be driven by the
  vendor's test tool only on a machine holding a vendor-signed pass for that machine, and nothing listens without it.

## Request

Adrian, 2026-11-30:

- "can we combine them into 1 tool that ships with prod can be used for qa as well as for apps to interact with each
  other"
- "the whole point is to just remove something that isn't needed in production. doesnt' mean i need to unecessarily
  complicate things"
- "how does that prevent customer from thinking that it's a backdoor etc? ... is there something that is only owned by
  me, that plugs in and can run the app or what?"
- "i have said multiple times that no fake data, so why the fuck is that still a thing?"

## Charter

- **Significance:** significant. It changes a locked contract clause (GC-A07), what ships to customers, three apps,
  the QA runner and the gate.
- **Depth:** D2. **Rigor:** standard. **Objective:** best shape.
- **Reopened from revision 3.** Cause: the no-fake-data ruling and the review. Scope: the mechanism, the unlock and
  the surface. The measured baseline carries over.

## What the no-fake-data ruling removes

The testing standard already says it (`docs/E2E-TESTING-STANDARD.md`): "no dummy data, no fucking made up shit. real
data. snapshot and restore." Revision 3 still carried seeding, page fixtures and script evaluation as things QA does.
They are not kept. With them gone, QA needs three things from an app and nothing else:

1. **Read the screen:** text, roles and positions of what the window shows, and a screenshot.
2. **Act like a person:** click, type, press keys, scroll, in a window nobody sees.
3. **Run real product actions:** the commands the app already offers to agents.

Everything else the QA server has today is a test power, and every test power is either fake data or a way to get it:

| Deleted, from the QA tool and from every app | Why |
|---|---|
| Script evaluation (`eval`) | It runs caller code inside the app and reaches every command and secret the page can |
| Page fixtures (`ipc_fixture.js`: replaces the app's answers) | Fake data |
| Mock provider (`rightkit_qa::mock::MockServer`) | Fake data |
| Seed commands (HeardRight `seed_history`) | Fake data |
| Data-root, store, suite and identity overrides | Redirected folders |
| Credential-owner mode (`--rightkit-qa-credentials`) | A secret reader in the shipped app |
| `test-mode`, `qa-native`, `devFeatures` | A second build |

## Current state (read 2026-11-30)

- **Two servers share one service name.** A release HeardRight serves `control-heardright` with `health`, `version`,
  `list_models` and `model_status` (`rightkit-agent-tools` `serve_commands`). A dev build serves the QA control server
  under the same name instead (`rightkit-qa` feature `control`, `src/embedded/`, 3,825 lines). The feature `qa-native`
  picks which.
- **The QA server's orders** (`embedded/mod.rs:1251-1480`): `set_viewport`, `focus`, `move`, `pointer`, `click`,
  `drag`, `wheel`, `key`, `type`, `wait`, `eval`, `dom`, `ax`, `screenshot`, `command`, and four lease orders. It
  listens only when launched with `RIGHTKIT_CONTROL_SERVICE` and a per-run token file.
- **What the second build costs** (broker receipts, Dell, 28 to 30 November):

  | App | Dev build after a release build of the same tree | Switching back |
  |---|---|---|
  | HeardRight | median 269 s (177 to 610; 5 builds) | not measured |
  | Pulse | median 578 s (381 to 1,039; 6 sets) | 115 to 191 s (4 sets) |

- **Fake data still in the apps:** HeardRight seeds history in four test files; CodeRight's
  `apps/coderight-tauri/qa-e2e/src/main.rs` uses a mock provider; Pulse's fixture tour was deleted today
  (pulse `d06d755e4`, pulse#645) and its notch view shots, Membrane overrides and core test overrides remain.
- **Release rule today.** M23 (`docs/APP-BOUNDARY.md`, enforced by `packages/release/release-switch-scan.mjs`):
  "release code cannot use env/settings to select a test, data-root, executable, library or identity". Classes S1
  (test activation), S2 (authority or identity), S3 (executable, library or model) and S4 (state or data root) are
  refused in a release binary. `RIGHTKIT_CONTROL_SERVICE` is S3 and `RIGHTKIT_QA_HIDDEN` is S1.
- **Pieces that already exist and are reused:** `rightkit-license` verifies an Ed25519-signed, device-bound token
  offline (`verify_token`, `lib.rs:552`); `rightkit-daemon` gives a current-user-only pipe and can verify the code
  signature of the program on the other end (`peer_signature.rs` `verify_peer`, `PeerPolicy::signed_by`);
  `rightkit-qa` snapshots and restores the owner's real data and credentials (`snapshot`).

## Drivers

| Id | Driver | Check |
|---|---|---|
| D1 | One build per commit | No `qa-native`, dev build or `devFeatures` exists; a QA run sends the broker no compile request |
| D2 | What is tested is what ships | The installed files under QA are the package-stage output, byte for byte (sha256) |
| D3 | No fake data | No seed, fixture, mock or redirect exists in the QA tool or any app; a scan refuses them |
| D4 | A customer cannot call it a back door | Nothing listens for driving on a machine without an owner pass; the interface is documented; no network path |
| D5 | Headless QA keeps working | The journeys pass in a window nobody sees, on the single build |
| D6 | Less machinery than today | Lines and gate rules deleted exceed those added (counted in the spike) |

## Prior art (fetched 2026-11-30)

| Project | Relevant fact | Verdict |
|---|---|---|
| Chrome remote debugging ([Chrome blog](https://developer.chrome.com/blog/remote-debugging-port)) | Shipped in production behind a launch switch. Malware used it, so "from Chrome 136 ... these switches will no longer be respected if attempting to debug the default Chrome data directory" | A launch switch alone must not unlock driving on real data. Reason for the pass |
| Android debug bridge ([Android docs](https://developer.android.com/tools/adb)) | Ships on every device, off by default; unlocked per computer by a key the owner accepts | Model reused: off by default, unlocked by a key, bound to one machine |
| [@wdio/tauri-service](https://github.com/webdriverio/desktop-mobile), [Tauri WebDriver guide](https://v2.tauri.app/develop/tests/webdriver/) | Tauri testing through a server embedded in the app; the only route on macOS | Confirms the driver belongs inside the app. Not reused: `rightkit-qa` owns the capability |

## Options

| Id | Option | D1 | D2 | D3 | D4 | D5 | D6 | Outcome |
|---|---|---|---|---|---|---|---|---|
| C-7 | One build. A fixed driving interface ships, with no test powers; it listens only where an owner pass is installed | yes | yes | yes | yes | to prove | yes | **selected** |
| C-6 | Revision 3: three levels, in-app grant prompt, grant store, Settings list | yes | yes | no: full level keeps `eval` and seeding | weak: a prompt any same-user program can pre-seed | to prove | no | withdrawn |
| C-4 | Ship today's QA server behind the launch variables alone | yes | yes | no | no: Chrome's lesson | yes | yes | rejected |
| C-1 | A QA library loaded by a hook | yes | yes | yes | no: a loader in the app is the back door | to prove | no | withdrawn |
| C-5 | Drive from outside the app only (UI Automation) | yes | yes | yes | yes | no: macOS has no such driver | yes | rejected |
| C-3 | Today: `qa-native`, two builds | no | no | no | yes | yes | no | rejected: 4.5 to 10 minutes per commit |

## Decision

This section is the revision 4 text. Where it disagrees with "Revision 6" and "Revision 5" above, those win: the owner pass is signed by a P-256 key held in the computer's security chip (not by Adrian's key, his phone or the `rightkit-license` verifier), there is no `right-ctl pass mint`, and two crates change (`rightkit-control` and `rightkit-qa`). Decision items 1, 2 and 4 to 8 stand as written.

1. **One build.** `qa-native`, the dev build, the qualify build, `DEV_TIER_FEATURES` and sidecar `devFeatures` are
   deleted. The installed dev app is the package output.
2. **Two doors, one service** (`control-<app>`, the fixed name `serve_commands` uses today; no variable selects it).

   | Door | Who | What | Unlocked by |
   |---|---|---|---|
   | Public | Agents (`right-ctl`, MCP) and other Right apps | The app's declared product commands, inside the hard exposure rules that exist today | Unchanged from today. Own apps are recognised by code signature (`verify_peer`) |
   | Owner | The QA runner | Driving: `set_viewport`, `focus`, `move`, `pointer`, `click`, `drag`, `wheel`, `key`, `type`, `wait`, `dom`, `ax`, `screenshot`, the lease orders | An owner pass on that machine, plus the per-run token |

   The owner door has no `eval`. `dom` and `wait` take a selector, a role or a text and return text, attributes,
   visibility and a box; the script that does it is the service's own, compiled in. A caller sends no code.
3. **The owner pass.** A small file signed with a private key only Adrian holds. The public key is compiled into the
   service. The pass names the machine (the `rightkit-license` device id), the apps and an expiry, and is verified
   offline with the same verifier licences use.
   - It lives at one fixed per-user path. No variable or setting can point elsewhere. It is signed, so a writable
     file is safe: nobody else can make one.
   - Without a valid pass the owner door does not exist: no listener, and the session variables are ignored and
     logged. That is every customer machine.
   - Minting is one command Adrian runs once per machine (`right-ctl pass mint`), with his key. No prompt, no grant
     store, no Settings list, no off switch.
4. **Order of events at launch.** The runner starts the app with the token-file variable (and `hidden`, `mute`). The
   service reads the pass from its fixed path, verifies signature, machine, app and expiry, and only then opens the
   owner door and honours the session options. Each connection must present the per-run token; the pass is
   re-checked per connection, never cached.
5. **QA runs on real data.** The runner refuses to start while the app runs, snapshots the real folders and
   credentials, runs, restores and verifies (GC-A10, unchanged). One run at a time per app per machine; a developer's
   running app must be quit first. That is today's rule, stated here because isolated suite roots go away.
6. **Never shipped and no longer built anywhere:** the table in "What the no-fake-data ruling removes".
7. **The gate builds once and runs no QA build.** QA runs outside the gate on an install of the package output,
   with the journey binary the compile stage built (`--from-cargo-json`, `--prebuilt-attestation`). This restores
   the prebuilt route of GC-I10 on purpose; its text is amended, not left superseded.
8. **A new small crate, `rightkit-control`,** holds the service so a shipped app does not link the QA harness. Its
   real dependencies (review C4): Tauri, `rightkit-daemon`, `rightkit-automation` (admission, lease, keys),
   `rightkit-roots`, `rightkit-license` (the verifier), and on Windows `webview2-com` and `windows` with one `wv2-*`
   feature. Moves in: `embedded/mod.rs` without `eval` and fixtures, `win_view.rs`, `mac_view.rs`, the token check,
   `mute_media.js`. Stays in `rightkit-qa`: snapshot, runner, journeys, receipts. `serve_commands` folds in.

## How this answers the back-door question

- On a customer's machine nothing listens for driving and nothing can turn it on: there is no pass, and only
  Adrian's key can make one.
- A pass works on one named machine. Copied to another machine it fails.
- There is no network path. The service is a current-user pipe that rejects remote clients (`rightkit-daemon`).
- The interface is documented in the product docs, with the three lines above. It is a developer mode that needs
  the vendor's signed file for one named machine, not a hidden switch.
- The public door is the product feature customers are told about: agents and other apps run the app's commands.

## Contract and rule changes (dated amendments, in the same commits as the code)

| Where | Today | Amendment |
|---|---|---|
| `docs/GATE-CONTRACT.md` GC-A07 (the clause and its "Definition" bullet) | "The dev copy is the release build ... plus exactly one feature, `qa-native`"; locked quote "Control server: dev only. Release cannot have it." | "2026-11-30 supersedes the 2026-11-02 definition. There is one build. The driving interface ships with no test powers and opens only for an owner pass." Quotes Adrian's four lines above. Needs his recorded yes because it reverses a locked sentence |
| GC-A09 | No `test-mode`; journeys on real data | Adds: no seed, fixture, mock or redirect in the QA tool or any app |
| GC-A10 | The installed-app guard looks for the QA marker | The guard checks that the app answers the owner door for a valid pass |
| GC-I10 | Superseded by GC-A07 (until Step 1C) | Restored: QA takes the compile stage's journey binary and compiles nothing |
| `docs/APP-BOUNDARY.md` M21, M23 | Test switch excluded from release; no selector in release | Unchanged in wording. S1 to S4 stay refused. One new class, below |
| `release-switch-scan.mjs`, `release-switch-registry.json` | Classes S1 to S7; `RIGHTKIT_QA_HIDDEN` S1, `RIGHTKIT_CONTROL_SERVICE` S3 | New class **S8, owner-session option**: the token-file variable, `RIGHTKIT_QA_HIDDEN`, `RIGHTKIT_QA_MUTE`. Source layer: an S8 name may be read only in the crate `rightkit-control`; anywhere else is `owner-session-read-outside-owner`. Binary layer: S8 names are allowed; S1 to S4, `--rightkit-qa-credentials` and the `test-mode` marker stay refused. `RIGHTKIT_CONTROL_SERVICE` is deleted, not moved. Runs in class A before compile |
| `qa-build-features.mjs`, `qa-control-scan.mjs`, `qa-web-pairing.mjs`, `qa-contract.mjs`, `stage-sidecar.mjs`, `development.mjs`, the dev-marker check in the scan | Assume a QA marker in a dev binary | Deleted or reduced to "no forbidden feature in any build" |
| `early-checks.mjs` EC-03 `qa-runner-pin-mismatch` | Config `qa.version` against the app's `rightkit-qa` requirement | Runner protocol version against the `rightkit-control` protocol version the app links |
| `rightkit-agent-tools` exposure rules (`exposure.rs`, `backends/control.rs:52`) | Bind the one service | Bind the public door, unchanged. The owner door is a separate path, as the QA build is today |
| New scan, class A | none | `no-fake-data`: refuses `seed_`, `fixture`, `mock` and data-root overrides in an app's journey code and QA config |

State at revision 6: the Step 1C amendments in `docs/GATE-CONTRACT.md` (0.6.96) already carry the "one build, no dev stage, no `qa-native` build" half of the GC-A07 and GC-A10 rows and the GC-I10 restoration. The reversal of the locked sentence "Control server: dev only. Release cannot have it." is not applied: it waits for Adrian's recorded yes ("Decisions needed from Adrian", item 2).

## Per-app migration (review C5)

| App | `qa-native` use today | Disposition |
|---|---|---|
| Pulse | QA control plugin; hidden mode; hub not tied to the notch; `qa-probes` | Service always compiled; the three behaviours become "an owner session is open" inside `rightkit-control` |
| Pulse | Fixture home, index root, suite root, managed root, hang file, Membrane overrides in the engine | Deleted today (pulse `d06d755e4`) |
| Pulse | Notch `qa-views`; Membrane `qa_env.rs` (48 sites); core `test-overrides` | Delete (pulse#645). Tests that need them become journeys on real data or are deleted |
| HeardRight | `seed_history` and typed QA commands | Seed deleted. A command a user can do becomes a product command; the rest is deleted |
| HeardRight | Suite-root and single-instance overrides (`heardright-env` `lib.rs:23-42`, `app_run.rs:185-196`) | Deleted; real root, one run at a time |
| HeardRight | Credential-owner entry (`main.rs:13-19`) | Deleted. Windows: the runner reads and restores Credential Manager items itself. macOS: open, A-3 |
| HeardRight | `qa-shot`, `in-app-shot`; `exclude_from_capture: !cfg!(feature = "qa-native")` | `screenshot` order; capture exclusion lifts only while an owner session is open |
| HeardRight | `agent_tools` module gated "not qa-native" (`app_lib.rs:86`) | Always on; one service, so the name race ends |
| CodeRight | 6 sites; mock provider in `qa-e2e/src/main.rs` | Mock deleted; journeys call the real provider on the owner's account, or the journey is deleted |

No app deletes its `qa-native` path until its journeys pass on the single build. Pulse J-001 has never run, so Pulse
has no baseline and goes last.

## Order of work

1. **Spike, throwaway (HeardRight, Windows).** Build once with the service always compiled and a real pass minted
   for the Dell. Run, hidden, from `qa-e2e/tests/release_windows.rs`:
   `about_legal::about_shows_the_version_and_the_notices` (rewritten from script to `dom` and `click`) and
   `dictation_capture::a_recording_from_the_real_microphone_seals`. `history::a_deleted_transcript_stays_deleted` is
   rewritten to delete a real transcript the test dictated, with no seed.
   - **Pass:** both journeys pass twice; no compile request reaches the broker during QA (by request id); installed
     files equal the package output (sha256); no visible window; start-up p95 within 5 percent of the release
     baseline; installer growth under 2 percent; release compile plus link grows by under 30 s.
   - **Negative, all must hold:** no pass, no listener; a pass for another machine is refused; an expired pass is
     refused; the session variables without a pass do nothing; a wrong token is refused; a second program cannot
     take the pipe name; no `eval` order exists; the public door still refuses dictation, delivery, history and
     pasteboard.
   - **Fail:** any line above. Then `qa-native` stays and this ADR is reopened.
2. RightKit: `rightkit-control`, the pass verifier and `right-ctl pass mint`, class S8 and the `no-fake-data` scan,
   the runner on the new crate, `eval`, fixtures and `mock` deleted from `rightkit-qa`.
3. HeardRight, then CodeRight, then Pulse, each by the table above.
4. Gate deletions and the contract amendments, in the same commits.
5. macOS after Windows, with its own spike.

Independent of this ADR and already ordered ahead of it (fix list A): H2 history per schema, H3 same-commit
snapshot, H1 prebuilt journey flags, F1 and F2 for the Pulse hub. HeardRight 0.1.260 is QA'd on today's path.

## Risks and assumptions to prove

| Id | Risk or assumption | Handling |
|---|---|---|
| R-1 | On a machine that holds a pass, a program already running as the user can copy the token or inject into the app | Accepted. That program can already drive the app with OS automation. It cannot mint a pass for another machine |
| R-2 | Adrian's signing key leaks | A pass is machine-bound and expires; the public key rotates with an app release. The key is kept like the release signing key |
| R-3 | A real-data run changes data a restore cannot undo (mail sent, an app uninstalled) | The standard already says so. Journeys skip such actions by a named list; the receipt does not claim them undone |
| A-1 | The journeys pass hidden with `dom`, `ax` and `click` and no script | Spike |
| A-2 | Always compiling the service costs under the spike's limits | Spike |
| A-3 | macOS credential snapshot works without the credential-owner mode | Open. Candidate: a runner helper signed with the same team id and keychain access group. Mac spike |
| A-4 | The web code has no branch that needs a QA build (`__RIGHTKIT_QA__`, `QA_BUILD`, 32 package files) | Not audited. Audited in step 2; each branch is deleted or made unconditional |

## Review findings answered (`ADR-0005-review-rev3.md`)

| Finding | Answer |
|---|---|
| C1 grant has no trust anchor, store or headless first run | No grants. The anchor is Adrian's key; the pass is a signed file at a fixed path; minting is one named command; a missing pass is a named refusal, not a hang |
| C2 "full" reaches the harm classes | No full level. `eval`, fixtures, seeding and the credential mode are deleted, not gated |
| C3 scan change under-specified | Class S8 defined with source and binary semantics, a negative finding id, file list and its class A placement |
| C4 crate dependencies understated | True list in decision 8; cost limits in the spike |
| C5 no per-app migration; isolation loss unstated | Table above; serial real-data runs stated in decision 5 |
| H1 heavier than the steer | Prompt, grant store, Settings list and off switch removed |
| H2 three levels are really two | Two doors |
| H3 transport unspecified | Fixed service name, current-user pipe, remote clients rejected, first-instance creation tested in the spike |
| H4 QA on real data in a customer's hands | A customer has no pass, so no driving and no runner session |
| H5 spike not falsifiable | Named tests, thresholds, negative list, fail rule |
| H6 amendments cite the wrong places | Table by file and clause; GC-A07's locked sentence named |
| H7 prebuilt route revives GC-I10 | Said so; GC-I10 amended |
| H8 web half hand-waved | `ipc_fixture.js` deleted; `mute_media.js` named; the rest is A-4, not claimed |

## Decisions needed from Adrian

1. **The owner pass (decision 3).** Recommended. The alternative is the per-run token alone, which is today's
   mechanism shipped to customers: simpler, but any program on any customer machine could start the app with the
   variables and drive it, which is the back door.
2. **Reversing "Control server: dev only. Release cannot have it."** (GC-A07). This ADR needs that sentence replaced.
3. **Real provider calls in CodeRight journeys** cost money per run, on your account. Yes, or those journeys go.

```yaml
schema: architecture-decision.v1
decision_id: ADR-0005
rev: 6
review_status: "revision 4 reviewed adversarially by the RR chat (31 messages); revisions 5 and 6 not independently reviewed"
record_worthiness: { hard_to_reverse: true, surprising_without_context: true, real_trade_off: true }
decision_status: accepted
realization_status: not_started
date: 2026-11-30
owner: rightkit-control
decision_authority: Adrian
decision_question: How does QA drive the shipped app on real data with one build and nothing a customer can call a back door?
alternatives:
  - { id: C-7, description: one build; fixed driving interface with no test powers; owner pass unlocks it per machine, disposition: selected }
  - { id: C-6, description: three levels with an in-app grant prompt (revision 3), disposition: withdrawn }
  - { id: C-4, description: ship the QA server behind launch variables alone, disposition: rejected }
  - { id: C-1, description: QA library loaded by a hook (revision 2), disposition: withdrawn }
  - { id: C-5, description: out-of-process drivers only, disposition: rejected }
  - { id: C-3, description: qa-native feature and two builds (today), disposition: rejected }
decision: C-7
rationale: One build and tested-equals-shipped. With fake data gone, QA needs only reads, input and product commands, so no test power ships. An owner pass for one machine and one OS account, signed by a P-256 key that rightkit-qa makes in the computer's security chip and checked by two judge files in rightkit-control, makes the driving door absent on customer machines. No phone, no Pulse, no elevated service (revision 6).
evidence_refs: [crates/rightkit-qa/src/embedded/mod.rs, crates/rightkit-license/src/lib.rs, crates/rightkit-daemon/src/peer_signature.rs, packages/release/release-switch-scan.mjs, docs/E2E-TESTING-STANDARD.md, docs/design/ADR-0005-review-rev3.md, "D:/scratch/pulse-qualify/build-receipts.json"]
consequences: [GC-A07 definition superseded, GC-I10 restored, release-switch class S8 added, no-fake-data scan added, enforcement rules EN1 to EN7 added with planted cases, qa-native and the dev build deleted, eval fixtures and mock deleted from rightkit-qa, two crates change (rightkit-control and rightkit-qa), driving interface documented as a product surface]
residual_risks: [R-1 same-user program on a pass-holding machine (also able to mint a pass; accepted), R-2 owner key exposure, R-3 effects a restore cannot undo, A-3 macOS credential snapshot open, A-4 web QA branches not audited, chip key creation without elevation not yet tried (fallback: non-exportable key in the Windows software key store)]
reversibility_and_exit: Until step 4 each app still has its qa-native path and returns to it by keeping the feature. After step 4 the dev build is gone; going back means restoring the gate's dev tier from git.
review_triggers: [spike fails, a test power is found reachable in a shipped build, a buyer requires the driving code absent rather than inert, the owner key is exposed]
dependents: [GATE-CONTRACT GC-A07 GC-A09 GC-A10 GC-I10, APP-BOUNDARY M21 M23, heardright, coderight, pulse, rightkit-control, rightkit-qa, rightkit-agent-tools]
related_decisions: [ADR-0001]
```
