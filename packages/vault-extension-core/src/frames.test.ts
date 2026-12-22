import assert from "node:assert/strict";
import test from "node:test";
import {
  type FillTarget,
  type FrameSnapshot,
  checkFillFrame,
  frameChanged,
  proposeOrigin,
  proposeUpdate,
  tabAgreesWithTop,
  validCaptureFields,
} from "./frames.js";

function frame(over: Partial<FrameSnapshot> = {}): FrameSnapshot {
  return {
    tabId: 1,
    frameId: 0,
    parentFrameId: -1,
    documentId: "DOC-TOP",
    documentLifecycle: "active",
    url: "https://login.example.com/signin",
    errorOccurred: false,
    ...over,
  };
}

function child(over: Partial<FrameSnapshot> = {}): FrameSnapshot {
  return frame({ frameId: 3, parentFrameId: 0, documentId: "DOC-SUB", url: "https://login.example.com/widget", ...over });
}

function target(over: Partial<FillTarget> = {}): FillTarget {
  return {
    tabId: 1,
    frameId: 0,
    documentId: "DOC-TOP",
    origin: "https://login.example.com",
    topOrigin: "https://login.example.com",
    topDocumentId: "DOC-TOP",
    ...over,
  };
}

test("origin proposal: https host, port kept, path and query dropped", () => {
  assert.deepEqual(proposeOrigin("https://Login.Example.com/a/b?q=1#f"), { ok: true, origin: "https://login.example.com" });
  assert.deepEqual(proposeOrigin("https://example.com:8443/"), { ok: true, origin: "https://example.com:8443" });
});

test("origin proposal refuses http, userinfo, IP literals, opaque and hostile schemes, and garbage", () => {
  const refused = [
    "http://example.com/",
    "https://user:pw@example.com/",
    "https://user@example.com/",
    "https://127.0.0.1/",
    "https://10.0.0.8:8443/",
    "https://[::1]/",
    "https://[2001:db8::1]/",
    "javascript:alert(1)",
    "data:text/html,hi",
    "about:blank",
    "file:///etc/hosts",
    "not a url",
    "",
  ];
  for (const url of refused) assert.equal(proposeOrigin(url).ok, false, url);
});

test("origin proposal: a look-alike is a different origin, never the real one", () => {
  const real = proposeOrigin("https://example.com/");
  for (const url of ["https://example.com.evil.test/", "https://examp1e.com/", "https://sub.example.com/", "https://example.com:444/"]) {
    const other = proposeOrigin(url);
    assert.ok(real.ok && other.ok && real.origin !== other.origin, url);
  }
});

test("fill: the top frame on its own document is allowed", () => {
  const verdict = checkFillFrame(frame(), frame(), []);
  assert.deepEqual(verdict, {
    ok: true,
    target: target(),
  });
});

test("fill: a same-origin child with a same-origin top ancestor is allowed", () => {
  const verdict = checkFillFrame(frame(), child(), [frame()]);
  assert.equal(verdict.ok, true);
});

test("fill: a cross-origin child is refused", () => {
  const verdict = checkFillFrame(frame(), child({ url: "https://evil.test/widget" }), [frame()]);
  assert.deepEqual(verdict, { ok: false, reason: "cross_origin_frame" });
});

test("fill: a child on the same host but another port is refused", () => {
  const verdict = checkFillFrame(frame(), child({ url: "https://login.example.com:8443/widget" }), [frame()]);
  assert.deepEqual(verdict, { ok: false, reason: "cross_origin_frame" });
});

test("fill: a cross-origin ancestor in the middle of the chain is refused even when the target is same-origin", () => {
  const middle = child({ frameId: 5, parentFrameId: 0, documentId: "DOC-MID", url: "https://ads.test/frame" });
  const leaf = child({ frameId: 9, parentFrameId: 5, documentId: "DOC-LEAF", url: "https://login.example.com/leaf" });
  const verdict = checkFillFrame(frame(), leaf, [middle, frame()]);
  assert.deepEqual(verdict, { ok: false, reason: "cross_origin_frame" });
});

test("fill: a chain that does not reach the top frame is refused", () => {
  const leaf = child({ frameId: 9, parentFrameId: 5 });
  assert.deepEqual(checkFillFrame(frame(), leaf, []), { ok: false, reason: "no_top_frame" });
  assert.deepEqual(checkFillFrame(frame(), leaf, [child({ frameId: 5, parentFrameId: 0 })]), {
    ok: false,
    reason: "no_top_frame",
  });
});

test("fill: a cross-origin parent omitted from the ancestor list is refused", () => {
  // Frame 3 is a child of frame 5, and frame 5 is a cross-origin frame. Listing only the top frame must not pass.
  const leaf = child({ frameId: 3, parentFrameId: 5, url: "https://login.example.com/widget" });
  assert.deepEqual(checkFillFrame(frame(), leaf, [frame()]), { ok: false, reason: "no_top_frame" });
});

test("fill: an ancestor that is not the named parent is refused", () => {
  // The target names frame 5 as its parent, but the list supplies frame 6 in its place.
  const leaf = child({ frameId: 3, parentFrameId: 5 });
  const substitute = child({ frameId: 6, parentFrameId: 0, url: "https://login.example.com/other" });
  assert.deepEqual(checkFillFrame(frame(), leaf, [substitute, frame()]), { ok: false, reason: "no_top_frame" });
});

test("fill: a complete same-origin chain through a nested frame is allowed", () => {
  const middle = child({ frameId: 5, parentFrameId: 0, documentId: "DOC-MID" });
  const leaf = child({ frameId: 9, parentFrameId: 5, documentId: "DOC-LEAF" });
  assert.equal(checkFillFrame(frame(), leaf, [middle, frame()]).ok, true);
});

test("fill: a detached or errored frame is refused", () => {
  assert.deepEqual(checkFillFrame(frame(), child({ errorOccurred: true }), [frame()]), { ok: false, reason: "no_frame" });
});

test("fill: a frame that is not active (cached, prerendered, unloaded) is refused", () => {
  for (const documentLifecycle of ["prerendered", "cached", "pending_deletion", null]) {
    assert.deepEqual(checkFillFrame(frame(), child({ documentLifecycle }), [frame()]), {
      ok: false,
      reason: "frame_not_active",
    }, String(documentLifecycle));
  }
});

test("fill: a frame with no document id is refused", () => {
  assert.deepEqual(checkFillFrame(frame(), child({ documentId: null }), [frame()]), { ok: false, reason: "no_document_id" });
});

test("fill: a frame or ancestor in another tab is refused", () => {
  assert.deepEqual(checkFillFrame(frame(), child({ tabId: 2 }), [frame()]), { ok: false, reason: "other_tab" });
  // An ancestor from another tab breaks the chain before the per-frame loop: refused as no top frame.
  assert.deepEqual(checkFillFrame(frame(), child(), [frame({ tabId: 2 })]), { ok: false, reason: "no_top_frame" });
});

test("fill: a top frame that is not frame 0 is refused", () => {
  assert.deepEqual(checkFillFrame(frame({ frameId: 4 }), frame({ frameId: 4 }), []), { ok: false, reason: "no_top_frame" });
});

test("fill: a target top frame whose document changed since the check is refused as navigated", () => {
  assert.deepEqual(checkFillFrame(frame({ documentId: "DOC-NEW" }), frame({ documentId: "DOC-OLD" }), []), {
    ok: false,
    reason: "navigated",
  });
});

test("fill: a top frame on a non-https or unproposable URL is refused", () => {
  const verdict = checkFillFrame(frame({ url: "http://login.example.com/" }), frame({ url: "http://login.example.com/" }), []);
  assert.deepEqual(verdict, { ok: false, reason: "insecure_page" });
});

test("change: any difference in the place cancels the fill", () => {
  const before = target();
  assert.equal(frameChanged(before, target()), null);
  assert.equal(frameChanged(before, target({ tabId: 2 })), "other_tab");
  assert.equal(frameChanged(before, target({ frameId: 3 })), "other_frame");
  assert.equal(frameChanged(before, target({ topDocumentId: "DOC-X" })), "navigated");
  assert.equal(frameChanged(before, target({ documentId: "DOC-X" })), "navigated");
  assert.equal(frameChanged(before, target({ origin: "https://other.example" })), "navigated");
  assert.equal(frameChanged(before, target({ topOrigin: "https://other.example" })), "navigated");
});

test("tab agreement: a navigation in flight (different origin or still loading) disagrees", () => {
  assert.equal(tabAgreesWithTop({ url: "https://login.example.com/x", status: "complete" }, frame()), true);
  assert.equal(tabAgreesWithTop({ url: "https://evil.test/", status: "complete" }, frame()), false);
  assert.equal(tabAgreesWithTop({ url: "https://login.example.com/x", status: "loading" }, frame()), false);
  assert.equal(tabAgreesWithTop({ url: "http://login.example.com/x", status: "complete" }, frame()), false);
});

test("update: proposed only for exactly one exact user name match", () => {
  const offered = [
    { id: "a", title: "A", username: "ada" },
    { id: "b", title: "B", username: "bob" },
  ];
  assert.deepEqual(proposeUpdate("ada", offered), { id: "a", title: "A" });
  assert.equal(proposeUpdate("Ada", offered), null);
  assert.equal(proposeUpdate("", offered), null);
  assert.equal(proposeUpdate("ada", [...offered, { id: "c", title: "C", username: "ada" }]), null);
});

test("capture: the host's limits apply to user name and password", () => {
  assert.equal(validCaptureFields("ada", "pw-synthetic-1"), true);
  assert.equal(validCaptureFields("", "pw-synthetic-1"), true);
  assert.equal(validCaptureFields("ada", ""), false);
  assert.equal(validCaptureFields("ada", "a\0b"), false);
  assert.equal(validCaptureFields("ada", "x".repeat(1024)), true);
  assert.equal(validCaptureFields("ada", "x".repeat(1025)), false);
  assert.equal(validCaptureFields("ada", "é".repeat(513)), false);
  assert.equal(validCaptureFields("a".repeat(256), "pw"), true);
  assert.equal(validCaptureFields("a".repeat(257), "pw"), false);
  assert.equal(validCaptureFields("ada\n", "pw"), false);
  assert.equal(validCaptureFields("ada\u0085", "pw"), false);
  assert.equal(validCaptureFields(5, "pw"), false);
  assert.equal(validCaptureFields("ada", null), false);
});

test("origin proposal: refuses http, userinfo, IP literals, opaque and garbage", () => {
  const refused = [
    "http://example.com/",
    "https://user:pw@example.com/",
    "https://user@example.com/",
    "https://127.0.0.1/",
    "https://10.0.0.8:8443/",
    "https://[::1]/",
    "https://[2001:db8::1]/",
    "about:blank",
    "data:text/html,hi",
    "file:///etc/passwd",
    "chrome-extension://abc/popup.html",
    "not a url",
    "",
  ];
  for (const url of refused) assert.equal(proposeOrigin(url).ok, false, url);
});

test("fill frame: the top frame of an https page is a target", () => {
  const top = frame();
  const verdict = checkFillFrame(top, top, []);
  assert.ok(verdict.ok);
  assert.equal(verdict.target.origin, "https://login.example.com");
  assert.equal(verdict.target.frameId, 0);
  assert.equal(verdict.target.documentId, "DOC-TOP");
});

test("fill frame: a same-origin subframe under a same-origin chain is a target", () => {
  const top = frame();
  const sub = child();
  const verdict = checkFillFrame(top, sub, [top]);
  assert.ok(verdict.ok);
  assert.equal(verdict.target.frameId, 3);
  assert.equal(verdict.target.topDocumentId, "DOC-TOP");
});

test("fill frame: a cross-origin subframe is refused", () => {
  const top = frame();
  const verdict = checkFillFrame(top, child({ url: "https://ads.example.net/frame" }), [top]);
  assert.deepEqual(verdict, { ok: false, reason: "cross_origin_frame" });
});

test("fill frame: a different port, scheme or sibling host is cross-origin", () => {
  const top = frame();
  for (const url of ["https://login.example.com:8443/x", "https://other.example.com/x", "http://login.example.com/x"]) {
    assert.equal(checkFillFrame(top, child({ url }), [top]).ok, false, url);
  }
});

test("fill frame: a same-origin frame under a cross-origin parent is refused", () => {
  const top = frame();
  const middle = frame({ frameId: 2, parentFrameId: 0, documentId: "DOC-MID", url: "https://evil.example.net/mid" });
  const inner = child({ frameId: 5, parentFrameId: 2 });
  assert.deepEqual(checkFillFrame(top, inner, [middle, top]), { ok: false, reason: "cross_origin_frame" });
});

test("fill frame: about:blank and srcdoc subframes are refused", () => {
  const top = frame();
  assert.equal(checkFillFrame(top, child({ url: "about:blank" }), [top]).ok, false);
  assert.equal(checkFillFrame(top, child({ url: "about:srcdoc" }), [top]).ok, false);
});

test("fill frame: inactive, errored or id-less documents are refused", () => {
  const top = frame();
  assert.deepEqual(checkFillFrame(frame({ documentLifecycle: "prerender" }), frame({ documentLifecycle: "prerender" }), []), { ok: false, reason: "frame_not_active" });
  assert.deepEqual(checkFillFrame(frame({ documentLifecycle: "cached" }), frame({ documentLifecycle: "cached" }), []), { ok: false, reason: "frame_not_active" });
  assert.deepEqual(checkFillFrame(frame({ documentLifecycle: null }), frame({ documentLifecycle: null }), []), { ok: false, reason: "frame_not_active" });
  assert.deepEqual(checkFillFrame(frame({ errorOccurred: true }), frame({ errorOccurred: true }), []), { ok: false, reason: "no_frame" });
  assert.deepEqual(checkFillFrame(frame({ documentId: null }), frame({ documentId: null }), []), { ok: false, reason: "no_document_id" });
  assert.equal(checkFillFrame(top, child({ documentLifecycle: "prerender" }), [top]).ok, false);
});

test("fill frame: an insecure top page is refused whatever the target", () => {
  const top = frame({ url: "http://login.example.com/" });
  assert.equal(checkFillFrame(top, top, []).ok, false);
});

test("fill frame: a chain that does not end at the top frame, or crosses tabs, is refused", () => {
  const top = frame();
  assert.deepEqual(checkFillFrame(top, child(), []), { ok: false, reason: "no_top_frame" });
  assert.deepEqual(checkFillFrame(top, child(), [child({ frameId: 4 })]), { ok: false, reason: "no_top_frame" });
  assert.equal(checkFillFrame(top, child(), [frame({ tabId: 2 })]).ok, false);
  assert.equal(checkFillFrame(top, child({ tabId: 2 }), [top]).ok, false);
  assert.deepEqual(checkFillFrame(frame({ frameId: 2 }), frame({ frameId: 2 }), []), { ok: false, reason: "no_top_frame" });
});

test("fill frame: frame 0 with a different document than the top report is refused", () => {
  assert.deepEqual(checkFillFrame(frame(), frame({ documentId: "DOC-OTHER" }), []), { ok: false, reason: "navigated" });
});

test("frame change: nothing changed is null", () => {
  assert.equal(frameChanged(target(), target()), null);
});

test("frame change: a new document in the same origin cancels the fill", () => {
  assert.equal(frameChanged(target(), target({ documentId: "DOC-NEW", topDocumentId: "DOC-NEW" })), "navigated");
  assert.equal(frameChanged(target(), target({ topDocumentId: "DOC-NEW" })), "navigated");
});

test("frame change: another origin, tab or frame cancels the fill", () => {
  assert.equal(frameChanged(target(), target({ origin: "https://evil.test", topOrigin: "https://evil.test" })), "navigated");
  assert.equal(frameChanged(target(), target({ topOrigin: "https://evil.test" })), "navigated");
  assert.equal(frameChanged(target(), target({ tabId: 2 })), "other_tab");
  assert.equal(frameChanged(target(), target({ frameId: 3 })), "other_frame");
});

test("tab and top frame must agree: a navigation in flight is not a place to fill", () => {
  const top = frame();
  assert.equal(tabAgreesWithTop({ url: "https://login.example.com/other", status: "complete" }, top), true);
  assert.equal(tabAgreesWithTop({ url: "https://evil.test/", status: "complete" }, top), false);
  assert.equal(tabAgreesWithTop({ url: "https://login.example.com/", status: "loading" }, top), false);
  assert.equal(tabAgreesWithTop({ url: "about:blank" }, top), false);
  assert.equal(tabAgreesWithTop({}, top), true);
});

test("update proposal: exactly one exact user name match proposes an update, else a new login", () => {
  const offered = [
    { id: "a", title: "Work", username: "ada@example.com" },
    { id: "b", title: "Home", username: "ada.home@example.com" },
    { id: "c", title: "Work 2", username: "ada@example.com" },
  ];
  assert.deepEqual(proposeUpdate("ada.home@example.com", offered), { id: "b", title: "Home" });
  assert.equal(proposeUpdate("ada@example.com", offered), null); // two items: never a guess
  assert.equal(proposeUpdate("Ada.Home@example.com", offered), null); // exact, case-sensitive
  assert.equal(proposeUpdate("", offered), null);
  assert.equal(proposeUpdate("nobody", offered), null);
});
