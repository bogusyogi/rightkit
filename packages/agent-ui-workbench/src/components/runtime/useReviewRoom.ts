import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke, listen } from "@rightkit/agent-ui-core/host/tauriHost";
import { isCouncilJoinLink, type RoomEvent, type RoomSnapshot } from "./reviewRoom.js";

/** The host's room commands. Pass a stable object: `refresh` follows its identity. */
export interface ReviewRoomTransport {
  status: () => Promise<RoomSnapshot | null>;
  join: (joinUrl: string) => Promise<RoomSnapshot | null>;
  say: (body: string) => Promise<unknown>;
}

/** The room commands of the shared Tauri shell (`rightkit-tauri-shell` `agent_room`). */
export const hostReviewRoomTransport: ReviewRoomTransport = {
  status: () => invoke<RoomSnapshot | null>("agent_room_status"),
  join: (joinUrl) => invoke<RoomSnapshot | null>("agent_room_join", { joinUrl }),
  say: (body) => invoke("agent_room_say", { body }),
};

/** Join, live refresh and speaking state of a review room. */
export function useReviewRoom(transport: ReviewRoomTransport = hostReviewRoomTransport) {
  const [joinLink, setJoinLink] = useState("");
  const [snapshot, setSnapshot] = useState<RoomSnapshot | null>(null);
  const [draft, setDraft] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const refresh = useCallback(async () => {
    setSnapshot(await transport.status());
  }, [transport]);

  useEffect(() => {
    let disposed = false;
    let stopEvent: (() => void) | undefined;
    let stopDisconnect: (() => void) | undefined;
    void listen<RoomEvent>("agent-room-event", () => {
      if (!disposed) void refresh().catch((reason) => setError(String(reason)));
    }).then((stop) => {
      stopEvent = stop;
    });
    void listen<string>("agent-room-disconnected", (event) => {
      if (!disposed) setError(event.payload);
    }).then((stop) => {
      stopDisconnect = stop;
    });
    return () => {
      disposed = true;
      stopEvent?.();
      stopDisconnect?.();
    };
  }, [refresh]);

  const dispositionById = useMemo(
    () => new Map((snapshot?.dispositions || []).map((item) => [item.disposition_id, item])),
    [snapshot?.dispositions],
  );

  async function join() {
    setPending(true);
    setError(null);
    try {
      setSnapshot(await transport.join(joinLink));
      setJoinLink("");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setPending(false);
    }
  }

  async function say() {
    const body = draft.trim();
    if (!body) return;
    setPending(true);
    setError(null);
    try {
      await transport.say(body);
      setDraft("");
      await refresh();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setPending(false);
    }
  }

  const canJoin = !pending && isCouncilJoinLink(joinLink);
  // A sealed room takes no more interjections.
  const canSay = Boolean(snapshot) && !snapshot?.sealed && !pending && Boolean(draft.trim());

  return {
    joinLink,
    setJoinLink,
    snapshot,
    draft,
    setDraft,
    pending,
    error,
    dispositionById,
    canJoin,
    canSay,
    join,
    say,
    refresh,
  };
}
