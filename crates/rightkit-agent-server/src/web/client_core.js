// Headless half of a browser client for the daemon: sign-in token, requests, the session event
// stream and the transcript rules. No markup and no wording; the host page renders.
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

  // sink: { cursor(), advance(seq), handle(event), reconnecting(error) }
  async function follow(sessionId, controller, sink) {
    let attempt = 0;
    while (!controller.signal.aborted) {
      try {
        const response = await fetch(`/sessions/${encodeURIComponent(sessionId)}/events?after=${sink.cursor()}`, {
          headers: { Authorization: "Bearer " + token(), Accept: "text/event-stream" },
          signal: controller.signal,
          cache: "no-store",
        });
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

  return { api, keepToken, readToken, renewalRefused, follow, applyMarker, sessionLabel, visibleSessions, briefArgs, diffLineKind, daemonModeName };
};
