// Meeting behaviour: start one now, join by code or link, mail a link, or schedule it in the calendar.
import { useState } from "react";
import { useWorkspaceClient, useWorkspaceHost, useWorkspaceState } from "../host.js";
import { isSubmitKey, type SubmitKeyEvent } from "../lib/keys.js";
import { meetUrlFromCode } from "../lib/meet.js";
import { useWorkspaceLabels, type WorkspaceModelOptions } from "./labels.js";

export function useMeetModel(o: WorkspaceModelOptions = {}) {
  const labels = useWorkspaceLabels(o.labels);
  const { createMeet, openExternal } = useWorkspaceClient();
  const activeAccount = useWorkspaceState((s) => s.activeAccount);
  const setErr = useWorkspaceHost().reportError;
  const showUndo = useWorkspaceHost().notify;
  const openComposeTo = useWorkspaceHost().composeTo;
  const setEventSeed = useWorkspaceState((s) => s.setEventSeed);
  const setView = useWorkspaceHost().openView;
  const [code, setCode] = useState("");
  const [starting, setStarting] = useState(false);

  async function startInstant() {
    if (!activeAccount || starting) return;
    setStarting(true);
    try {
      const sp = await createMeet(activeAccount);
      if (sp.meeting_uri) {
        await openExternal(sp.meeting_uri);
        showUndo(labels.meetReady(sp.meeting_code));
      }
    } catch (e) {
      setErr(String(e));
    } finally {
      setStarting(false);
    }
  }
  async function emailLink() {
    if (!activeAccount) return;
    try {
      const sp = await createMeet(activeAccount);
      openComposeTo("", labels.meetInviteSubject, labels.meetInviteBody(sp.meeting_uri || "", sp.meeting_code));
      showUndo(labels.meetLinkAdded);
    } catch (e) {
      setErr(String(e));
    }
  }
  function join() {
    const url = meetUrlFromCode(code);
    if (!url) {
      setErr(labels.meetInvalidCode);
      return;
    }
    openExternal(url).catch((e) => setErr(String(e)));
  }
  function schedule() {
    setEventSeed({ summary: labels.meetSeedTitle, withMeet: true });
    setView("calendar");
  }

  return {
    /** No account: nothing can be started, scheduled or mailed. Joining by code still works. */
    disabled: !activeAccount,
    starting,
    canStart: !!activeAccount && !starting,
    startLabel: starting ? labels.meetCreating : labels.meetNew,
    startInstant,
    code,
    setCode,
    canJoin: !!code.trim(),
    join,
    /** For the code field: Enter joins. */
    codeKeyDown: (event: SubmitKeyEvent) => {
      if (isSubmitKey(event)) join();
    },
    schedule,
    emailLink,
  };
}
