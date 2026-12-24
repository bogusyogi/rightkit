// Headless half of a browser client for the daemon: sign-in token and its renewal, requests, the
// session event stream, event dispatch, the transcript rules, guest sign-in and limits, card
// actions, slash commands and file browser rules. No markup and no wording; the host page renders.
"use strict";

globalThis.createAgentWebClient = function createAgentWebClient(config) {
  const { tokenKey, token, placeholderTitles = [] } = config;

  function keepToken(value) {
    try { sessionStorage.setItem(tokenKey, value); } catch (error) { console.warn("sign-in token not kept for reload: sessionStorage refused it", error.name); }
  }

  function readToken() {
    const hash = new URLSearchParams(location.hash.slice(1));
    const fromHash = hash.get("token");
    if (fromHash) {
      keepToken(fromHash);
      const url = new URL(location.href);
      url.hash = "";
      if (hash.get("session")) url.searchParams.set("session", hash.get("session"));
      history.replaceState(null, "", url.pathname + url.search);
      return fromHash;
    }
    try { return sessionStorage.getItem(tokenKey); } catch (_) { return null; }
  }

  async function api(method, path, body) {
    const headers = { Authorization: "Bearer " + token() };
    if (body !== undefined) headers["Content-Type"] = "application/json";
    const response = await fetch(path, {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
      cache: "no-store",
    });
    const text = await response.text();
    let data = null;
    try { data = text ? JSON.parse(text) : null; } catch (_) { data = text; }
    if (!response.ok) {
      const message = (data && data.error && (data.error.message || data.error)) || (data && data.message) || text || response.statusText;
      const error = new Error(`${response.status}: ${typeof message === "string" ? message : JSON.stringify(message)}`);
      error.status = response.status;
      throw error;
    }
    return data;
  }

  // True when the daemon refused the renewal, so the browser session is over.
  async function renewalRefused() {
    const current = token();
    if (!current || !current.startsWith("w_")) return false;
    try {
      await api("POST", "/web/credential/renew");
    } catch (error) {
      return error.status === 401 || error.status === 404;
    }
    return false;
  }

  const RENEW_EVERY_MS = 15 * 60 * 1000;

  // Renews the browser credential every quarter hour and when the page comes back into view. A
  // refused renewal ends the session: the stream that stream() answers is stopped, then ended() runs.
  function keepRenewed({ stream, ended }) {
    async function renew() {
      if (!await renewalRefused()) return;
      const current = stream();
      if (current) current.abort();
      ended();
    }
    setInterval(renew, RENEW_EVERY_MS);
    document.addEventListener("visibilitychange", () => {
      if (!document.hidden) renew();
    });
  }

  async function replayGap(sessionId, controller, sink) {
    for (;;) {
      if (controller.signal.aborted) return;
      const page = await api("GET", `/sessions/${encodeURIComponent(sessionId)}/events/replay?after=${sink.cursor()}&limit=1000`);
      const before = sink.cursor();
      for (const event of (page && page.events) || []) sink.handle(event);
      if (page && typeof page.next === "number" && page.next > sink.cursor()) sink.advance(page.next);
      if (!page || page.complete || sink.cursor() === before) return;
    }
  }

  // sink: { cursor(), advance(seq), handle(event), reconnecting(error), ended(error)? }
  // A 401 is final: the link or credential was revoked or has expired, or the daemon restarted.
  // Following stops, and the host hears it through ended, or through reconnecting without it.
  async function follow(sessionId, controller, sink) {
    let attempt = 0;
    while (!controller.signal.aborted) {
      try {
        const response = await fetch(`/sessions/${encodeURIComponent(sessionId)}/events?after=${sink.cursor()}`, {
          headers: { Authorization: "Bearer " + token(), Accept: "text/event-stream" },
          signal: controller.signal,
          cache: "no-store",
        });
        if (response.status === 401) {
          const error = new Error("event stream: HTTP 401");
          if (sink.ended) sink.ended(error); else sink.reconnecting(error);
          return;
        }
        if (response.status === 404 && attempt === 0) {
          await api("POST", `/sessions/${encodeURIComponent(sessionId)}/resume`, {});
          attempt += 1;
          continue;
        }
        if (!response.ok || !response.body) throw new Error("event stream: HTTP " + response.status);
        attempt = 1;
        const reader = response.body.getReader();
        const decoder = new TextDecoder();
        let buffer = "";
        for (;;) {
          const { value, done } = await reader.read();
          if (done) break;
          buffer += decoder.decode(value, { stream: true });
          let split;
          while ((split = buffer.indexOf("\n\n")) >= 0) {
            const frame = buffer.slice(0, split);
            buffer = buffer.slice(split + 2);
            const data = frame.split("\n").filter((line) => line.startsWith("data:")).map((line) => line.slice(5).replace(/^ /, "")).join("\n");
            if (!data) continue;
            let parsed = null;
            try { parsed = JSON.parse(data); } catch (error) { console.warn("SSE frame skipped: not JSON", error.name); }
            if (!parsed) continue;
            if (parsed.$kind === "streamResyncRequired") {
              await replayGap(sessionId, controller, sink);
              continue;
            }
            try { sink.handle(parsed); } catch (error) { console.warn("SSE frame skipped: handler failed", error.name); }
          }
        }
      } catch (error) {
        if (controller.signal.aborted) return;
        sink.reconnecting(error);
      }
      await new Promise((resolve) => setTimeout(resolve, 1000));
    }
  }

  // Applies a rewind or redo marker to history = { turns, turn, rewound }; each turn owns nodes.
  function applyMarker(history, event) {
    let marker = null;
    try { marker = JSON.parse(event.text || "null"); } catch (_) { return; }
    if (event.injectedBy === "rewind" && marker && marker.rewind) {
      const cut = history.turns.map((t) => t.createdAt).lastIndexOf(marker.rewind.messageCreatedAt);
      if (cut < 0) return;
      const removed = history.turns.splice(cut);
      for (const turn of removed) for (const node of turn.nodes) node.hidden = true;
      history.rewound.push(removed);
      history.turn = history.turns[history.turns.length - 1] || null;
    } else if (event.injectedBy === "redo") {
      const restored = history.rewound.pop();
      if (!restored) return;
      for (const turn of restored) for (const node of turn.nodes) node.hidden = false;
      history.turns.push(...restored);
      history.turn = history.turns[history.turns.length - 1] || null;
    }
  }

  // Starts a new turn; a new message ends the chance to redo what was rewound.
  function openTurn(history, createdAt) {
    history.rewound = [];
    history.turn = { createdAt, nodes: [] };
    history.turns.push(history.turn);
  }

  // Call once the token is in place. A guest sees only the shared session; anyone else lists
  // their own sessions and opens the one named in the page address, if any.
  async function signIn(value, sharedTitle) {
    const who = await api("GET", "/guest/whoami");
    keepToken(value);
    if (who && who.guest) {
      return { guest: who, sessions: [{ id: who.sessionId, title: sharedTitle }], open: who.sessionId };
    }
    return { guest: null, sessions: null, open: new URLSearchParams(location.search).get("session") };
  }

  const canApprove = (guest) => !guest || Boolean(guest.canApprove);
  const decisionOutcome = (approved) => (approved ? "approved" : "denied");
  // A guest watches the shared session: it writes nothing, stops nothing and lists no sessions.
  const canWrite = (guest) => !guest;
  const canStop = (guest, busy) => Boolean(busy) && canWrite(guest);

  const settledCards = new WeakSet();
  // True the first time for a card: its first outcome stands, however many events report it.
  function settleFirst(card) {
    if (!card || settledCards.has(card)) return false;
    settledCards.add(card);
    return true;
  }

  // What one stream event changes, in the order the host applies it. view is the host's page
  // state: { lastSeq, live, liveReasoning, plan, hasApproval(id), hasQuestion(id),
  // tool(id) -> { hasOutput } or null }. live, liveReasoning and plan are read as present or not.
  function streamChanges(view, event) {
    const changes = [];
    const push = (type, fields) => changes.push({ type, ...fields });
    // Kinds the daemon never stores carry the number of the newest stored event, and may be sent
    // before it is stored: neither they nor a resync request move the resume position.
    const unstored = ["assistantDelta", "toolOutputDelta", "toolArgumentsPartial", "persistenceFailed", "streamResyncRequired"];
    if (!unstored.includes(event.$kind) && typeof event.seq === "number" && event.seq > view.lastSeq) push("seq", { seq: event.seq });
    switch (event.$kind) {
      case "userMessageSubmitted":
        push("endLive", { answer: true, reasoning: true });
        push("userMessage", { event });
        push("busy", { busy: true });
        break;
      case "assistantDelta": {
        const reasoning = Boolean(event.isReasoning);
        if (!(reasoning ? view.liveReasoning : view.live)) push("startLive", { reasoning });
        push("appendLive", { reasoning, text: event.text || "" });
        break;
      }
      case "assistantMessageCompleted": {
        const content = event.message && typeof event.message.content === "string" ? event.message.content : null;
        if (content !== null) push(view.live ? "replaceLive" : "answer", { content });
        push("endLive", { answer: true, reasoning: true });
        push("busy", { busy: false });
        push("sessionsChanged");
        break;
      }
      case "toolCallStarted":
        if (view.live) push("endLive", { answer: true, reasoning: false });
        push("tool", { call: event.call || {} });
        break;
      case "toolOutputDelta":
        if (view.tool(event.callId)) push("toolOutput", { id: event.callId, text: event.text || "" });
        break;
      case "toolResultAdded": {
        const result = event.result || {};
        const card = view.tool(result.toolCallId);
        if (card) {
          push("toolDone", { id: result.toolCallId, failed: Boolean(result.isError), output: !card.hasOutput && result.summary ? result.summary : null });
        } else if (result.summary) {
          push("toolSummary", { text: result.summary });
        }
        push("approvalSettled", { id: result.toolCallId, outcome: result.isError ? "notRun" : "approved" });
        if (view.plan) push("planSettled", { summary: result.summary ? String(result.summary).split("\n")[0] : null });
        break;
      }
      case "toolApprovalRequested": {
        const call = event.call || {};
        if (!view.hasApproval(call.id)) push("approval", { call, proposedChange: event.proposedChange ? String(event.proposedChange) : null, policySource: event.policySource || null });
        break;
      }
      case "userQuestionAsked":
        if (!view.hasQuestion(event.questionId)) push("question", { questionId: event.questionId, questions: event.questions || [] });
        break;
      case "userQuestionAnswered":
        push("questionSettled", { id: event.questionId });
        break;
      case "planPresented":
        push("plan", { planId: event.planId, plan: event.plan || "" });
        break;
      case "toolApprovalResolved":
        push("approvalSettled", { id: event.toolCallId || (event.call && event.call.id), outcome: decisionOutcome(event.approved) });
        break;
      case "usageUpdated":
        push("usage", {
          costUsd: typeof event.costUsd === "number" ? event.costUsd : null,
          contextPercent: typeof event.contextPercent === "number" ? event.contextPercent * 100 : null,
        });
        break;
      case "runFailed":
        push("runFailed", { reason: event.message || event.error || event.kind || null });
        push("busy", { busy: false });
        break;
      case "runInterrupted":
        push("interrupted");
        push("endLive", { answer: true, reasoning: false });
        push("busy", { busy: false });
        break;
      case "humanSteeringInjected":
        push("marker", { event });
        break;
      case "sessionCompacted":
        push("compacted");
        break;
      default:
        break;
    }
    return changes;
  }

  function sessionLabel(session) {
    return session.title && !placeholderTitles.includes(session.title)
      ? session.title
      : (session.preview || session.title || session.id);
  }

  function visibleSessions(data) {
    const list = Array.isArray(data) ? data : (data && data.sessions) || [];
    return list
      .filter((s) => !s.parentSessionId && s.status !== "archived")
      .sort((a, b) => String(b.updatedAt).localeCompare(String(a.updatedAt)));
  }

  // null for a guest, whose one session came from signIn.
  async function listSessions(guest) {
    if (!canWrite(guest)) return null;
    return visibleSessions(await api("GET", "/sessions"));
  }

  // What the new session's folder field holds: what is there, or else the first listed folder.
  function defaultWorkspace(typed, sessions) {
    if (typed) return typed;
    const recent = sessions.find((s) => s.workspaceRoot);
    return recent ? recent.workspaceRoot : "";
  }

  // The row being opened; one that is not listed is known by its id alone.
  const sessionRow = (sessions, sessionId) => sessions.find((s) => s.id === sessionId) || { id: sessionId };

  // Names the open session in the page address, where signIn reads it back after a reload.
  function keepSessionAddress(sessionId) {
    const url = new URL(location.href);
    url.searchParams.set("session", sessionId);
    history.replaceState(null, "", url.pathname + url.search);
  }

  // Cost to four places and context use to one; what the daemon did not report is left out.
  // contextText(percent) is the host's wording.
  function usageParts({ costUsd, contextPercent }, contextText) {
    const parts = [];
    if (costUsd !== null) parts.push("$" + costUsd.toFixed(4));
    if (contextPercent !== null) parts.push(contextText(contextPercent.toFixed(1)));
    return parts;
  }

  function briefArgs(argumentsJson) {
    try {
      const args = JSON.parse(argumentsJson || "{}");
      const value = args.command || args.path || args.file_path || args.url || args.query || args.pattern;
      if (typeof value === "string") return value.length > 90 ? value.slice(0, 87) + "…" : value;
    } catch (_) { }
    return "";
  }

  function diffLineKind(line) {
    if (line.startsWith("+++") || line.startsWith("---")) return "file";
    if (line.startsWith("@@")) return "hunk";
    if (line.startsWith("+")) return "add";
    if (line.startsWith("-")) return "del";
    return "";
  }

  const modeNames = { Plan: "plan", Ask: "ask", AcceptEdits: "accept-edits", AutoSafe: "auto-safe", Bypass: "bypass" };

  function daemonModeName(reply) {
    const name = reply && typeof reply.mode === "string" ? reply.mode : "";
    return modeNames[name] || "";
  }

  const sessionPath = (id) => `/sessions/${encodeURIComponent(id)}`;

  // "provider::model" names a provider; anything else is a bare model.
  function newSessionBody({ title, workspaceRoot, permissionMode, model, channel }) {
    const body = { title, workspaceRoot, permissionMode, mcpChannel: channel };
    if (model) {
      const split = model.indexOf("::");
      if (split > 0) {
        body.providerId = model.slice(0, split);
        body.model = model.slice(split + 2);
      } else {
        body.model = model;
      }
    }
    return body;
  }

  function modelRef(session) {
    return session.providerId ? `${session.providerId}::${session.model}` : session.model;
  }

  const createSession = (fields) => api("POST", "/sessions", newSessionBody(fields));

  // The permission mode pick on its way, per session.
  const picks = new Map();

  async function picksSettled(sessionId) {
    for (let pick = picks.get(sessionId); pick; pick = picks.get(sessionId)) await pick;
  }

  // Waits for it, and rejects with its error, sending nothing, when it fails.
  async function sendMessage(session, text) {
    await picksSettled(session.id);
    const body = { text };
    if (session.workspaceRoot) body.workspaceRoot = session.workspaceRoot;
    return api("POST", `${sessionPath(session.id)}/messages`, body);
  }

  // Sends what is in the composer. draft is { read(), clear() }; command(text) runs a slash command
  // and resolves to whether the text was one; sending(on) brackets the request.
  // The draft is cleared only once it was taken, and not if it was edited in the meantime.
  // Resolves to { outcome } of "command", "refused" (nothing to send, or no session), "sent" or
  // "failed" with its error.
  async function submitDraft({ draft, session, command, sending }) {
    const text = draft.read();
    const taken = (outcome) => {
      if (draft.read() === text) draft.clear();
      return { outcome };
    };
    if (text.startsWith("/") && await command(text)) return taken("command");
    if (!text.trim() || !session) return { outcome: "refused" };
    sending(true);
    try {
      await sendMessage(session, text);
      return taken("sent");
    } catch (error) {
      return { outcome: "failed", error };
    } finally {
      sending(false);
    }
  }

  const interrupt = (sessionId) => api("POST", `${sessionPath(sessionId)}/interrupt`, {});
  const compact = (sessionId) => api("POST", `${sessionPath(sessionId)}/compact`, {});
  const redo = (sessionId) => api("POST", `${sessionPath(sessionId)}/redo`, {});

  const decideApproval = (sessionId, toolCallId, approved) =>
    api("POST", `${sessionPath(sessionId)}/tool-approval`, { toolCallId, approved });
  const answerQuestion = (sessionId, questionId, answers) =>
    api("POST", `${sessionPath(sessionId)}/answer-question`, { questionId, answers });
  // Approving also sets the mode at the daemon, so it waits for the pick as a send does.
  async function resolvePlan(sessionId, planId, approved) {
    if (approved) await picksSettled(sessionId);
    return api("POST", `${sessionPath(sessionId)}/resolve-plan`, { planId, approved });
  }

  // replies[i] = { typed, chosen } for questions[i]; an unanswered question is left out.
  function questionAnswers(questions, replies) {
    const answers = {};
    questions.forEach((q, index) => {
      const typed = replies[index].typed.trim();
      const chosen = replies[index].chosen;
      if (typed) answers[String(index)] = q.multiSelect ? [...chosen, typed] : typed;
      else if (chosen.length) answers[String(index)] = q.multiSelect ? chosen : chosen[0];
    });
    return answers;
  }

  function prettyArgs(argumentsJson) {
    const args = argumentsJson || "";
    try { return JSON.stringify(JSON.parse(args), null, 2); } catch (_) { return args; }
  }

  // body.beforeSeq forks before that message; without it the whole session is forked.
  async function fork(sessionId, body) {
    const forked = await api("POST", `${sessionPath(sessionId)}/fork`, body);
    await api("POST", `${sessionPath(forked.id)}/resume`, {});
    return forked;
  }

  async function rewindPoints(sessionId) {
    const points = await api("GET", `${sessionPath(sessionId)}/rewind/points`);
    return Array.isArray(points) ? points : [];
  }

  // The daemon lists the oldest point first.
  const lastRewindPoint = (points) => points[points.length - 1] || null;

  // The one point that is this message; the same text at another time is another prompt.
  function findRewindPoint(points, message) {
    const named = points.filter((p) => p.createdAt === message.createdAt && p.text === message.text);
    return named.length === 1 ? named[0] : null;
  }

  async function rewind(sessionId, point) {
    const report = await api("POST", `${sessionPath(sessionId)}/rewind`, { point, mode: "both" });
    return {
      restored: ((report && report.filesRestored) || []).length,
      conflicts: ((report && report.fileConflicts) || []).length,
    };
  }

  // Changes the permission mode and records it on every row of that session. Picks of one
  // session are written one at a time, so the last one is the one a send waits for.
  function setMode(sessionId, mode, rows) {
    const write = async () => {
      const applied = daemonModeName(await api("POST", `${sessionPath(sessionId)}/permission-mode`, { mode }));
      for (const row of rows) {
        if (row && row.id === sessionId) row.permissionMode = applied || null;
      }
      return applied;
    };
    const before = picks.get(sessionId) || Promise.resolve();
    const pick = before.then(write, write).finally(() => {
      if (picks.get(sessionId) === pick) picks.delete(sessionId);
    });
    picks.set(sessionId, pick);
    return pick;
  }

  // commands is an object keyed by command name; the values are the host's descriptions.
  function parseSlash(text, commands) {
    const match = /^\/(\S+)(?:\s+(.*))?$/.exec(text.trim());
    if (!match || !(match[1] in commands)) return null;
    return { name: match[1], arg: match[2] };
  }

  // Command names to hint while the first word of a one-line prompt is being typed.
  function slashMatches(text, commands) {
    const match = /^\/(\S*)$/.exec(text.split("\n")[0]);
    if (!match || text.includes("\n")) return [];
    return Object.keys(commands).filter((name) => name.startsWith(match[1]));
  }

  // The folder the file browser shows: the open session's, or else the one typed for a new session.
  const browseRoot = (session, typed) => (session && session.workspaceRoot) || typed.trim();

  // The actions below work on the open session and do nothing without one. page is the host's:
  // { session(), sessions(), history (as for applyMarker), forkTitle(session), open(sessionId),
  // setDraft(text), showMode(mode), modeApplied(mode), rewound(restored, conflicts), done(name),
  // refused(name), failed(name, error) }.

  // Forks before the message and puts its text back in the composer, to be edited and sent.
  async function forkBefore(page, message) {
    const session = page.session();
    if (!session) return;
    try {
      const forked = await fork(session.id, { beforeSeq: message.seq, title: page.forkTitle(session) });
      await page.open(forked.id);
      page.setDraft(message.text || "");
      page.done("forkBefore");
    } catch (error) {
      page.failed("forkBefore", error);
    }
  }

  // Rewinds to a point and gives its prompt back. What the host then says belongs to no turn, so a
  // later rewind does not hide it.
  async function applyRewind(page, point) {
    const { restored, conflicts } = await rewind(page.session().id, point);
    page.history.turn = null;
    page.rewound(restored, conflicts);
    if (point.text) page.setDraft(point.text);
  }

  async function rewindTo(page, message) {
    const session = page.session();
    if (!session) return;
    try {
      const point = findRewindPoint(await rewindPoints(session.id), message);
      if (!point) {
        page.refused("rewind");
        return;
      }
      await applyRewind(page, point);
    } catch (error) {
      page.failed("rewind", error);
    }
  }

  async function undoTurn(page) {
    const session = page.session();
    if (!session) return;
    try {
      const point = lastRewindPoint(await rewindPoints(session.id));
      if (!point) {
        page.refused("undo");
        return;
      }
      await applyRewind(page, point);
    } catch (error) {
      page.failed("undo", error);
    }
  }

  async function redoTurn(page) {
    const session = page.session();
    if (!session) return;
    try {
      await redo(session.id);
      page.done("redo");
    } catch (error) {
      page.failed("redo", error);
    }
  }

  // The picker then shows the mode the daemon applied, or the earlier one when the pick failed; a
  // session opened in the meantime keeps its own.
  async function pickMode(page, mode) {
    const session = page.session();
    if (!session) return;
    const sessionId = session.id;
    const previous = session.permissionMode || "";
    const show = (value) => {
      const open = page.session();
      if (open && open.id === sessionId) page.showMode(value);
    };
    try {
      const applied = await setMode(sessionId, mode, [session, ...page.sessions()]);
      show(applied);
      page.modeApplied(applied);
    } catch (error) {
      show(previous);
      page.failed("mode", error);
    }
  }

  // Runs one of the client's own slash commands and resolves to whether the text was one.
  // commands is as for parseSlash. page is as above, with { modes(), help(), newSession(), files(),
  // usage(name), stop() }. fork and compact do nothing without an open session.
  async function runSlash(text, commands, page) {
    const command = parseSlash(text, commands);
    if (!command) return false;
    const { name, arg } = command;
    const session = page.session();
    const id = session && session.id;
    switch (name) {
      case "help":
        page.help();
        break;
      case "new":
        page.newSession();
        break;
      case "files":
        page.files();
        break;
      case "mode": {
        const mode = arg && arg.trim();
        if (!mode || !page.modes().includes(mode)) page.usage(name);
        else {
          page.showMode(mode);
          await pickMode(page, mode);
        }
        break;
      }
      case "undo":
        await undoTurn(page);
        break;
      case "redo":
        await redoTurn(page);
        break;
      case "fork":
        if (!id) break;
        try {
          const forked = await fork(id, { title: page.forkTitle(session) });
          await page.open(forked.id);
          page.done(name);
        } catch (error) {
          page.failed(name, error);
        }
        break;
      case "compact":
        if (!id) break;
        try {
          await compact(id);
          page.done(name);
        } catch (error) {
          page.failed(name, error);
        }
        break;
      case "stop":
        await page.stop();
        break;
      default:
        return false;
    }
    return true;
  }

  const folderName = (path) => (path ? path.split(/[\\/]/).filter(Boolean).pop() : "");
  const parentPath = (path) => path.split("/").slice(0, -1).join("/");

  // Directories first, then by name.
  function sortEntries(entries) {
    return entries.sort((a, b) => (a.kind === b.kind ? a.name.localeCompare(b.name) : a.kind === "directory" ? -1 : 1));
  }

  async function workspaceTree(workspaceRoot, path) {
    const query = new URLSearchParams({ workspaceRoot });
    if (path) query.set("path", path);
    const tree = await api("GET", "/workspace/tree?" + query.toString());
    return { entries: sortEntries((tree && tree.entries) || []), truncated: Boolean(tree && tree.truncated) };
  }

  function workspaceFile(workspaceRoot, path) {
    const query = new URLSearchParams({ workspaceRoot, path });
    return api("GET", "/workspace/file?" + query.toString());
  }

  // New output keeps the reader at the bottom only when they were already near it.
  function keepAtBottom(view, add) {
    const pinned = view.scrollHeight - view.scrollTop - view.clientHeight < 80;
    add();
    if (pinned) view.scrollTop = view.scrollHeight;
  }
  function appendMention(text, path) {
    return (text && !text.endsWith(" ") ? text + " " : text) + "@" + path + " ";
  }

  // The page below is the same object the actions above take, with page.history = pageState() and
  // the drawing and showing methods each function names. The host draws; these keep the state.

  function pageState() {
    const state = { token: null, guest: null, sessions: [], current: null, stream: null, busy: false, filesPath: "" };
    resetTranscript(state);
    return state;
  }

  function resetTranscript(state) {
    Object.assign(state, {
      lastSeq: 0, live: null, liveReasoning: null, tools: new Map(), approvals: new Map(), questions: new Map(),
      plan: null, turns: [], turn: null, rewound: [],
    });
  }

  // Adds a drawn node to the transcript and to the turn it belongs to, so a rewind can hide it.
  function appendNode(history, view, node) {
    keepAtBottom(view, () => {
      view.append(node);
      if (history.turn) history.turn.nodes.push(node);
    });
    return node;
  }

  // page.showBusy(busy, { stoppable, writable })
  function setBusy(page, busy) {
    const { guest } = page.history;
    page.history.busy = busy;
    page.showBusy(busy, { stoppable: canStop(guest, busy), writable: canWrite(guest) });
  }

  // page.approvalSettled(card, outcome)
  function settleApproval(page, id, outcome) {
    const card = page.history.approvals.get(id);
    if (settleFirst(card)) page.approvalSettled(card, outcome);
  }

  // page.questionSettled(card)
  function settleQuestion(page, id) {
    const card = page.history.questions.get(id);
    if (settleFirst(card)) page.questionSettled(card);
  }

  // page.planSettled(card, outcome)
  function settlePlan(page, outcome) {
    const card = page.history.plan;
    if (settleFirst(card)) page.planSettled(card, outcome);
  }

  // Sends one card's answer: lock(true) holds its controls, settled() runs once the daemon took it,
  // and a refusal gives the controls back before failed(error).
  async function answerCard({ lock, send, settled, failed }) {
    lock(true);
    try {
      await send();
      settled();
    } catch (error) {
      lock(false);
      failed(error);
    }
  }

  // One change of streamChanges. page draws: startLive(reasoning) -> node, appendText(node, text),
  // setText(node, text), answer(content), userMessage(event), tool(call) -> card,
  // toolOutput(card, text), toolDone(card, failed), toolSummary(text), approval(change) -> card,
  // question(change) -> card, plan(change) -> card, usageChanged(change), runFailed(reason),
  // interrupted(), compacted(); planSettled gets the result's first line, or null.
  function applyChange(page, change) {
    const state = page.history;
    switch (change.type) {
      case "seq":
        state.lastSeq = change.seq;
        break;
      case "endLive":
        if (change.answer) state.live = null;
        if (change.reasoning) state.liveReasoning = null;
        break;
      case "startLive":
        if (change.reasoning) state.liveReasoning = page.startLive(true);
        else state.live = page.startLive(false);
        break;
      case "appendLive":
        page.appendText(change.reasoning ? state.liveReasoning : state.live, change.text);
        break;
      case "replaceLive":
        page.setText(state.live, change.content);
        break;
      case "answer":
        page.answer(change.content);
        break;
      case "userMessage":
        openTurn(state, change.event.createdAt);
        page.userMessage(change.event);
        break;
      case "busy":
        setBusy(page, change.busy);
        break;
      case "sessionsChanged":
        refreshSessions(page).catch(() => {});
        break;
      case "tool":
        if (!state.tools.has(change.call.id)) state.tools.set(change.call.id, { card: page.tool(change.call), hasOutput: false });
        break;
      case "toolOutput":
        showOutput(page, state.tools.get(change.id), change.text);
        break;
      case "toolDone": {
        const tool = state.tools.get(change.id);
        page.toolDone(tool.card, change.failed);
        if (change.output) showOutput(page, tool, change.output);
        break;
      }
      case "toolSummary":
        page.toolSummary(change.text);
        break;
      case "approval":
        state.approvals.set(change.call.id, page.approval(change));
        break;
      case "approvalSettled":
        settleApproval(page, change.id, change.outcome);
        break;
      case "question":
        state.questions.set(change.questionId, page.question(change));
        break;
      case "questionSettled":
        settleQuestion(page, change.id);
        break;
      case "plan":
        state.plan = page.plan(change);
        break;
      case "planSettled":
        settlePlan(page, change.summary);
        break;
      case "usage":
        page.usageChanged(change);
        break;
      case "runFailed":
        page.runFailed(change.reason);
        break;
      case "interrupted":
        page.interrupted();
        break;
      case "marker":
        applyMarker(state, change.event);
        break;
      case "compacted":
        page.compacted();
        break;
      default:
        break;
    }
  }

  function showOutput(page, tool, text) {
    page.toolOutput(tool.card, text);
    tool.hasOutput = tool.hasOutput || Boolean(text);
  }

  function handleEvent(page, event) {
    const state = page.history;
    const view = {
      lastSeq: state.lastSeq,
      live: state.live,
      liveReasoning: state.liveReasoning,
      plan: state.plan,
      hasApproval: (id) => state.approvals.has(id),
      hasQuestion: (id) => state.questions.has(id),
      tool: (id) => state.tools.get(id) || null,
    };
    for (const change of streamChanges(view, event)) applyChange(page, change);
  }

  // What opening a session decides before anything is drawn.
  function openingOf(history, sessionId) {
    const current = sessionRow(history.sessions, sessionId);
    return { current, readOnly: !canWrite(history.guest), busy: Boolean(current.turnActive) };
  }

  // Leaves the open session's stream and follows this one from its start. page.cleared() empties
  // the transcript, page.opened(session, { readOnly }) shows the session, page.reconnecting(error),
  // page.streamEnded(), page.focusPrompt().
  function openSession(page, sessionId) {
    const state = page.history;
    if (state.stream) state.stream.abort();
    resetTranscript(state);
    page.cleared();
    const { current, readOnly, busy } = openingOf(state, sessionId);
    state.current = current;
    page.opened(current, { readOnly });
    setBusy(page, busy);
    keepSessionAddress(sessionId);
    const controller = new AbortController();
    state.stream = controller;
    follow(sessionId, controller, {
      cursor: () => state.lastSeq,
      advance: (seq) => { state.lastSeq = seq; },
      handle: (event) => handleEvent(page, event),
      reconnecting: (error) => page.reconnecting(error),
      ended: () => page.streamEnded(),
    });
    if (!readOnly) page.focusPrompt();
  }

  // page.showSessions(sessions); a guest lists none.
  async function refreshSessions(page) {
    const sessions = await listSessions(page.history.guest);
    if (!sessions) return;
    page.history.sessions = sessions;
    page.showSessions(sessions);
  }

  // Lists the sessions again and opens this one, which may be new to the list.
  async function showSession(page, sessionId) {
    await refreshSessions(page);
    openSession(page, sessionId);
  }

  // Creates a session from the form's fields, as createSession takes them, and opens it.
  // page.sessionCreated() puts the form away once the daemon has made it.
  async function startSession(page, fields) {
    const created = await createSession(fields);
    page.sessionCreated();
    await showSession(page, created.id);
  }

  // Enter sends what is typed; with Shift it is a new line, and while composing it picks a candidate.
  const sendsOnKey = (event) => event.key === "Enter" && !event.shiftKey && !event.isComposing;

  // Keeps what a sign-in entry grants and says how to go on: a guest has the one shared session,
  // anyone else lists their sessions before opening the one the address names.
  function admit(history, entry) {
    if (entry.guest) {
      history.guest = entry.guest;
      history.sessions = entry.sessions;
    }
    return { guest: entry.guest || null, list: !entry.guest, open: entry.open || null };
  }

  // Signs in and shows what the token may see: a guest the shared session, anyone else their
  // sessions and the one the address names. page.sharedTitle, page.signedIn(),
  // page.guestEntered(guest, canApprove).
  async function enter(page, value) {
    const state = page.history;
    state.token = value;
    const entry = await signIn(value, page.sharedTitle);
    page.signedIn();
    const { guest, list, open } = admit(state, entry);
    if (guest) page.guestEntered(guest, canApprove(guest));
    if (list) await refreshSessions(page);
    if (open) openSession(page, open);
  }

  const signInFailure = (error, kept) => ({ refused: error.status === 401, kept });

  // Signs in with value. page.signInFailed(error, { refused, kept }): refused for a 401, kept for
  // a token this client read rather than one the person typed.
  async function signInWith(page, value, kept = false) {
    try {
      await enter(page, value);
    } catch (error) {
      page.signInFailed(error, signInFailure(error, kept));
    }
  }

  // A credential the daemon no longer renews: the token is forgotten.
  function endSession(page) {
    page.history.token = null;
    page.sessionEnded();
  }

  // Keeps the credential renewed and signs in with the linked or kept token, if there is one.
  // page.sessionEnded(), page.signInNeeded().
  function start(page) {
    const state = page.history;
    keepRenewed({ stream: () => state.stream, ended: () => endSession(page) });
    const value = readToken();
    if (value) signInWith(page, value, true);
    else page.signInNeeded();
  }

  async function stopTurn(page) {
    const session = page.session();
    if (!session) return;
    try {
      await interrupt(session.id);
    } catch (error) {
      page.failed("stop", error);
    }
  }

  // Where the file browser is at path, or null with no folder to browse. location is what to name
  // it, parent the path above (null at the top) and tree the listing on its way.
  function browseAt(history, typed, path) {
    const root = browseRoot(history.current, typed);
    if (!root) return null;
    const at = path || "";
    history.filesPath = at;
    return { location: at || root, parent: at ? parentPath(at) : null, tree: workspaceTree(root, at) };
  }

  // A workspace file as the text a viewer shows. words: { truncated, unreadable(file) }.
  function fileText(file, words) {
    if (typeof file.content !== "string") return words.unreadable(file);
    return file.content + (file.truncated ? words.truncated : "");
  }

  return {
    api, keepToken, readToken, renewalRefused, follow, applyMarker, sessionLabel, visibleSessions, briefArgs, diffLineKind, daemonModeName,
    newSessionBody, modelRef, createSession, sendMessage, submitDraft, interrupt, compact, redo, setMode,
    decideApproval, answerQuestion, resolvePlan, questionAnswers, prettyArgs, fork, rewindPoints, lastRewindPoint, findRewindPoint, rewind,
    parseSlash, slashMatches, folderName, parentPath, sortEntries, workspaceTree, workspaceFile, appendMention,
    openTurn, signIn, canApprove, decisionOutcome, streamChanges,
    keepRenewed, canWrite, canStop, settleFirst, listSessions, defaultWorkspace, sessionRow, keepSessionAddress, usageParts, runSlash,
    browseRoot, forkBefore, rewindTo, undoTurn, redoTurn, pickMode, keepAtBottom,
    pageState, resetTranscript, appendNode, setBusy, settleApproval, settleQuestion, settlePlan, answerCard,
    applyChange, handleEvent, openSession, refreshSessions, enter, signInWith, start, stopTurn, browseAt, fileText,
    openingOf, admit, signInFailure, endSession, showSession, startSession, sendsOnKey,
  };
};
