# Service hosting: one rule for every shared resident

6 December 2026. An amendment to the R11 decision service, the Membrane hosting record and CodeRight's device-link plan. Documents only: nothing here is built, compiled or run, and this file is not permission to build, push, publish or install.

**Status.** Confirmed by Adrian, 7 December 2026, in the RightKit audit chat: "docs/SERVICE-HOSTING.md is confirmed, including withdrawing the host rank. Change its status line to say so." This includes the reversal of the OD1 host rank named below. His earlier words of 6 December: "We should have that hosted, like everything standardized." and "Why don't we just finish it now and do it and change the PR". Recorded in bogusyogi/rightkit#2099. A document still carries no build, push, publish or install approval.

**The one thing this reverses.** The host rank in OD1, which he ratified on 4 December (`docs/DECISION-SERVICE.md` section 5 and section 16). It is named here so that he confirms the reversal knowingly. Everything else below restates what he has already ruled: the Membrane hosting record of 4 December and RL15 of 6 December.

Read at: RightKit `d2e5eaee` (main) and `dafac39e` (this branch), Pulse `8936488e`, CodeRight `3720521a` and its PR #835 at `ea2648b5`. Reading only.

Corrected on 6 December after three reviews, read at Pulse `7ad3a246`: rule 4's retry is limited to what is safe to repeat, Pulse's Membrane record is signed, and H-5 names the three work-order pages that must carry this file's rows.

## 1. Why

Three shared background services follow three different lifetime rules.

| Service | Rule today | Where it is written |
|---|---|---|
| Membrane resident | The app that starts it owns it. It is never preempted. When that app quits, the other open app starts its own | Pulse `membrane/docs/decisions/2026-12-04-membrane-resident-hosting.md`; CodeRight RL15 (`AMENDMENT_2026-12-06.md`); the owner lock in `rightkit-context-runtime` |
| Intelligence resident | Rank: Pulse 0, HeardRight 1, CodeRight 2, MailRight 3. An app with a lower number that opens later takes over at a request boundary | `docs/DECISION-SERVICE.md` section 5 and OD1; `docs/DECISION-SERVICE-HANDOFF.md` RK-D5 |
| Device circle host | Pulse only. A machine with CodeRight and no Pulse has no host, so a phone has nothing to pair with | CodeRight RL3; `handoffs/FOR_PULSE_AGENT.md` P6, open since 3 December; link contract gap G6 |

Every host runs the same verified payload over the same data, so which app hosts changes nothing the user can see. A takeover therefore buys nothing and costs a restart and a failure path. The circle rule leaves CodeRight unable to pair a phone on its own, which RL1 (CodeRight runs without Pulse) needs.

## 2. The rule

It applies to the Membrane resident, the intelligence resident and the device circle host.

1. **A visible app hosts.** A resident runs only while a Right app that may host it is open. For Pulse, open means the app is running. For CodeRight, open means its ServiceHost has at least one client holding presence (RL15 rule 2).
2. **First to start owns.** The first eligible app to need the service starts it and owns it. One resident per service, per machine and per OS user, enforced by that service's own lock.
3. **No takeover.** An app that opens later uses the resident that is already running, whatever app it is. Nothing is handed over while the owner is open.
4. **The owner quits.** Its resident stops, after a bounded drain of requests in flight. The next app that needs the service starts its own at its next use. A caller that loses the host may retry once only where a repeat is safe: a read, a request known not to have been sent, or an operation with a durable idempotency key. Anything else comes back as uncertain and is settled by a read-back. A Membrane write whose outcome is unknown is never replayed.
5. **Nothing runs with no app open.** Where the service supports it (Membrane, intelligence), a call with no resident is a one-shot that leaves no process and no lease.
6. **One exception, already in the plan.** The always-on computer runs `pulse-engine` as a service with no desktop session (RK-D18; Prana SRV-0 and SRV-2). It is a persistent host, named as such in the circle's member list and in status. This file adds nothing to what that computer hosts, and no other machine runs a resident without a visible app.
7. **Same payload, same state.** Each service has one verified, versioned payload per platform and one state root per OS user. Whichever app hosts opens that payload and that state. A host adds no device list, key store, grant store, index or model copy of its own.
8. **Separate services stay separate.** Each keeps its own process, lock and lease. The rule is shared; the locks are not.
9. **Say who hosts.** Each service's status carries a host field (`pulse`, `coderight`, another app's id, `none`), as RL15 rule 13 already gives Membrane. One view lists every service with its host, on the desktop and on the phone.
10. **Hosting gives no authority.** Caller verification for the intelligence resident (RK-D5), payload verification for Membrane, and pairing approval, scopes and revocation for the circle all stand as written. A host sees only what it could see as a caller. Hosting the circle is transport and device identity only: it gives the host app no access to another app's records, so CodeRight hosting the circle reads nothing of Prana's task journal.

Who may host: any host app for the intelligence resident (as R11 already says); Pulse or CodeRight for Membrane (as signed); Pulse or CodeRight for the circle (new). Another app becomes a circle host only by its own amendment.

## 3. What this changes

| Document | Reads today | Becomes |
|---|---|---|
| `docs/DECISION-SERVICE.md` section 5, row "Rank"; section 16, OD1 | Lower number wins and takes over at a request boundary | Every host of this service registers at one rank, 0. `rightkit-daemon` asks for a takeover only against a strictly higher number (`discovery.rs`, `should_request_takeover`), so none is ever asked for. No new mechanism |
| `docs/DECISION-SERVICE.md` section 14, D-J11 and D-J14 | A takeover journey; retrieval "throughout a host takeover" | The host-change journey in section 7 below; retrieval throughout a host change |
| `docs/DECISION-SERVICE-HANDOFF.md` RK-D1 | Lists the error `host_handoff` | `host_handoff` has no producer and is left out at the CW1 freeze. A stopped host is found by the client's existing retry, for reads and unsent requests only (rule 4) |
| `docs/DECISION-SERVICE-HANDOFF.md` RK-D5 | "Rank, lower number wins, and only a strictly lower number takes over" | Rule 2 to rule 4 above |
| Pulse `membrane/docs/decisions/2026-12-04-membrane-resident-hosting.md` | Signed on Pulse main since 6 December: Adrian confirmed B3 to the Prana lead (Pulse `5cc3c50`). The 3 December record it amends still reads as before at lines 12, 47 and 57 | Unchanged: it is the rule this file extends. Its line changes to the 3 December record and to `membrane/AGENTS.md` are still to apply |
| CodeRight RL3 (`BINDING_DELTA.md`), `ARCHITECTURE.md` section 3 and section 12, link contract L2 | CodeRight's daemon is an endpoint under the circle Pulse hosts | One circle. Pulse hosts it while Pulse is open. With Pulse not installed or not running and a CodeRight hosting client attached, CodeRight's daemon hosts the same circle |
| CodeRight `handoffs/FOR_PULSE_AGENT.md` P6; link contract G6 | Open: how a CodeRight-only machine joins or hosts the circle | Answered: the second of P6's three options, a host role the shared crates give any eligible endpoint |
| `docs/ORTHIC-MASTER-IMPLEMENTATION-PLAN.md` section 6 | The three policies "must not share a lease or policy accidentally" | One policy, separate leases (rule 8) |

The eight R11 files are not edited by this amendment, because other repositories pin them by hash. Where they and this file disagree on hosting, this file wins. The next R11 revision folds it in and issues new pins.

## 4. What does not change

- The shared speech service keeps its own role order in `rightkit-dictation-runtime`. HeardRight's owner has first call on it and it is in use. It moves to this rule only in a window of HeardRight's own.
- `rightkit-daemon` keeps rank and takeover for every other service that uses them. This file sets one service's ranks equal; it removes no code.
- Membrane's calls stay one-shot `membrane` children, and its owner lock (gate G-02) stays the thing that enforces one resident.
- The claim proof (RK-D26), the key-transfer gate (RK-D29) and every approval rule are untouched. A circle hosted by CodeRight pairs, scopes and revokes exactly as one hosted by Pulse.
- No new crate, daemon, gateway or registry. The host role goes into the existing device-link crates (R2 rule 2).

## 5. Work, by owner

Each row rides an order that already opens the same files. No row is a new plan.

| Id | Work | Owner and existing order | When |
|---|---|---|---|
| H-1 | Contract: the host field and the status shape for all three services; the circle host role named as a RightKit entry point | Prana lead, with MSH-1 and LMD-1 | CW1 freeze |
| H-2 | Intelligence resident registers every host at rank 0; `host_handoff` left out of RK-D1 | Prana lead, RK-D5 and RK-D1 | With RK-D5 |
| H-3 | Circle host role moves behind the RightKit entry point, so a second kind of host can use it. Pulse keeps its wiring, screens and copy. The role's logic is already RightKit's (`pulse_core::devicelink` re-exports `rightkit-device-link-core`); the host service is `pulse/engine/src/devicelink_host.rs`, 7,095 lines | Prana lead, CIR-2, the one package that opens that file | CW2b |
| H-4 | CodeRight's daemon hosts the circle through that entry point when no host holds the lock and a client is attached. Behind one host option, off until its journey passes, as RL15 rule 14 does for Membrane | CodeRight lead, LNK-2 (ask R15) | After CW2b, as LNK-2 already is |
| H-5 | Records in Pulse: the 4 December record's line changes applied to the 3 December record and `membrane/AGENTS.md`; this ruling added to `APPROVALS.md`; the pages of MSH-1, LMD-1 and CIR-2 amended for H-1 to H-3, and CIR-2's write set extended to the RightKit entry point. Each page says it is complete in itself, so an agent given one alone would not see this file | Prana lead | Before the CW1 freeze for H-1; before CIR-2 is issued for H-3 |
| H-6 | Records in CodeRight: RL3's effect, P6 and G6 answered, in PR #835 while it is open | CodeRight lead | Before LNK-2 or MBR-1 is issued |
| H-7 | The combined "who hosts what" view | Each app's own client, from the H-1 status shape | With each service |

The Dell package audit lead writes none of this. Until H-1 is frozen it makes no structural change (merge, split, rename, retire, public API) to `rightkit-daemon`, `rightkit-context-runtime`, `rightkit-device-link*`, `rightkit-mesh*` or `rightkit-agent-local-models`; verified correctness fixes stay in scope. Finding A04 (delivery against pairing device-link layers) takes its disposition from H-3's boundary.

As every ruling does, this one needs its issue in each owning repository and its line in each owning contract. Each lead files its own.

## 6. To verify at G0, by reading, before any of it is written

1. **Where the circle's state lives.** Pulse opens it at its hub state directory, under `devicelink` (`devicelink_host.rs`, `DeviceLinkHost::start`). CodeRight cannot open a Pulse-private directory on a machine without Pulse. Record where the one registry must live so that both hosts open it, and the migration for a circle that already exists.
2. **One device identity per machine.** The identity seed is in the OS credential store under the service name `pulse.device-link` (`rightkit-device-link-core`, `identity.rs`). Confirm a signed CodeRight can read the entry a signed Pulse wrote, and the reverse, on macOS and Windows. If it cannot, record how access is shared. The phone must see one computer, not two.
3. **Equal rank has no other effect.** Confirm rank in `rightkit-daemon` is used only by `should_request_takeover` and `takeover_obliges_yield` for this service's registration, and that rank 0 for every host changes nothing for another service.
4. **The relay admits a circle hosted by CodeRight.** Read `relay_admit` and the push gateway route PSH-3 uses, and record what a CodeRight-only machine needs to register.

Any of the four that fails comes back to Adrian with the evidence before H-3 or H-4 is written.

### Results

Recorded from rightkit#2112. The Prana lead checked by reading only, at Pulse `6b3ed35` and RightKit `16e2950e`, and reports that the owner asked for each failure to be given a fix instead of being returned to him. File and line references: [pulse#835 comment](https://github.com/bogusyogi/pulse/issues/835#issuecomment-7464549483).

1. **Circle state: fails.** It lives in Pulse's private application data. Fix: `<data base>/Orthic Labs/DeviceLink/state`, opened under the circle lock, with a one-time migration that never deletes the old folder in code.
2. **One device identity: passes on Windows, fails on macOS.** The legacy file-keychain item admits only its creator. Fix, recorded in the issue as the owner's instruction: a shared Keychain access group under the Apple Team ID in the data-protection keychain; Pulse copies the same seed once and CodeRight never mints one.
3. **Equal rank: passes, with a correction to the wording above.** Rank is read in more places than item 3 names (host election, `obliging_rank`, `should_request_takeover`, `takeover_obliges_yield`, `plan_host`, and display in hello and pong). All compare strictly, so rank 0 everywhere causes no takeover and does not affect another service. Condition: the service's `known_roles` is empty or all 0.
4. **Relay: admission passes once 1 and 2 hold; push fails.** Admission is by registry membership. Push has no gateway route: the host calls APNs with the `pulse.push` credential and keeps registrations under Pulse's root. Fix: registrations move with the circle state and `pulse.push` joins the access group.

**Open before the fixes to 2 and 4 are built.** An access group for local keychain items conflicts with the owner's ruling on rightkit#884, recorded in rightkit#771: no team-wide, any-app or access-group sharing of local keychain items. This file does not change that ruling; the owner decides.

## 7. Acceptance

Installed builds, Adrian's real devices and data, no mocks. Each owner assigns the journey its id in its own manifest.

| Journey | Passes when | Owner |
|---|---|---|
| Host change, intelligence (replaces D-J11) | HeardRight is hosting; Pulse opens and uses HeardRight's resident, with no takeover. HeardRight quits; the next request is answered once, by a resident Pulse starts | Pulse, HeardRight |
| Membrane host | CJ-52, as written | CodeRight |
| Circle on CodeRight alone | On a machine with CodeRight and no Pulse, a phone pairs and signs one approval | CodeRight |
| Circle, Pulse arrives | Pulse is then installed and opened on that machine: the same circle, no second pairing, one entry for the computer. With both apps open there is exactly one host, and status names it | Pulse, CodeRight |
| Always-on host | The always-on computer shows as a host in status and in the circle with no desktop session | Pulse |
| Who hosts what | The desktop and the phone list each service with its host, and the list follows a host change | Each app |
