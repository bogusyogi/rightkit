import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { errorMessage } from "../lib/engine.js";
import {
  type PlaybackMeta,
  playbackClose,
  playbackControl,
  playbackFrame,
  playbackOpen,
  playbackSetGain,
  playbackStatus,
  PLAYBACK_REFRESHED,
} from "../lib/media.js";

/** Draw one binary frame reply onto the canvas; returns the decoded header. */
function drawFrame(canvas: HTMLCanvasElement, buf: ArrayBuffer | Uint8Array) {
  const bytes = buf instanceof Uint8Array ? buf : new Uint8Array(buf);
  if (bytes.length < 24) return null;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const w = view.getUint32(0, true);
  const h = view.getUint32(4, true);
  const frame = view.getUint32(8, true);
  const total = view.getUint32(12, true);
  const pts = view.getFloat64(16, true);
  const rgba = new Uint8ClampedArray(w * h * 4);
  rgba.set(bytes.subarray(24, 24 + w * h * 4));
  if (canvas.width !== w) canvas.width = w;
  if (canvas.height !== h) canvas.height = h;
  canvas.getContext("2d")?.putImageData(new ImageData(rgba, w, h), 0, 0);
  return { frame, total, pts };
}

/** `control("loop", ...)` arguments that turn the whole-timeline loop on or off. */
const loopToggle = (meta: PlaybackMeta | null): [number, number] =>
  meta?.loop ? [-1, 0] : [0, meta?.duration_ms ?? 0];

/** The last line of a playback error with directory paths cut to file names; null when there is none. */
export function tidyPlaybackError(error: string | null): string | null {
  if (!error) return null;
  const last = error.split("\n").filter(Boolean).pop() ?? error;
  return last.replace(/\S*\/([^\s/]+)/g, "$1");
}

/** A seek request for a player: a new one, even for the same time, each time `seek` is called. */
export function useSeekRequest() {
  const [seekRequest, setSeekRequest] = useState<{ ms: number; n: number } | null>(null);
  const seek = (timeS: number) => setSeekRequest({ ms: timeS * 1000, n: Date.now() });
  return { seekRequest, seek };
}

/**
 * Native playback session: frames are decoded and composited in Rust (FFmpeg +
 * wgpu) and painted on `canvasRef` as RGBA; the browser never decodes the timeline.
 * `dir` plays the canonical project revision.
 */
export function useNativePlayback({ dir, seekRequest, onStatus, onError }: {
  dir?: string;
  seekRequest?: { ms: number; n: number } | null;
  onStatus?: (meta: PlaybackMeta) => void;
  onError?: (message: string) => void;
}) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [meta, setMeta] = useState<PlaybackMeta | null>(null);
  const [state, setState] = useState<"loading" | "ready" | "error">("loading");
  const [error, setError] = useState<string | null>(null);
  const drawing = useRef(false);

  const apply = useCallback(
    (m: PlaybackMeta) => {
      setMeta(m);
      onStatus?.(m);
    },
    [onStatus],
  );

  const draw = useCallback(async () => {
    if (drawing.current) return;
    drawing.current = true;
    try {
      const buf = await playbackFrame();
      const canvas = canvasRef.current;
      if (canvas) drawFrame(canvas, buf);
    } catch {
      // transient (session replaced mid-frame); the status loop surfaces errors
    } finally {
      drawing.current = false;
    }
  }, []);

  // Open/replace the session for this source.
  useEffect(() => {
    let cancelled = false;
    setState("loading");
    setError(null);
    (async () => {
      try {
        const m = await playbackOpen({ dir });
        if (cancelled) return;
        apply(m);
        setState("ready");
        await draw();
      } catch (e) {
        if (!cancelled) {
          const msg = errorMessage(e);
          setError(msg);
          setState("error");
          onError?.(msg);
        }
      }
    })();
    return () => {
      cancelled = true;
      void playbackClose().catch(() => undefined);
    };
  }, [dir, apply, draw, onError]);

  // External seek requests (e.g. timeline scrub).
  useEffect(() => {
    if (!seekRequest || state !== "ready") return;
    void playbackControl("seek", seekRequest.ms)
      .then(apply)
      .then(() => draw())
      .catch(() => undefined);
  }, [seekRequest, state, apply, draw]);

  // The session was rebuilt under a paused player (a colour grade changed): repaint.
  useEffect(() => {
    if (state !== "ready") return;
    const repaint = () => void draw().catch((e) => setError(errorMessage(e)));
    window.addEventListener(PLAYBACK_REFRESHED, repaint);
    return () => window.removeEventListener(PLAYBACK_REFRESHED, repaint);
  }, [state, draw]);

  // Frame pump while playing.
  useEffect(() => {
    if (state !== "ready" || !meta?.playing) return;
    let live = true;
    const pump = async () => {
      while (live) {
        await draw();
        const still = await playbackStatus().catch(() => null);
        if (!still || !still.playing) {
          if (still) apply(still);
          return;
        }
        apply(still);
        if (!live) return;
        await new Promise((r) => setTimeout(r, 8));
      }
    };
    void pump();
    return () => {
      live = false;
    };
  }, [state, meta?.playing, draw, apply]);

  const control = (cmd: string, value?: number, value2?: number) =>
    playbackControl(cmd, value, value2)
      .then(apply)
      .then(() => draw())
      .catch((e) => setError(errorMessage(e)));

  const toggleLoop = () => control("loop", ...loopToggle(meta));
  /** A timeline preview whose audio is not playing. */
  const silent = Boolean(meta && meta.audio !== "on" && meta.kind === "timeline");

  return { canvasRef, meta, state, error, control, toggleLoop, silent };
}

type StageSession = { opened: boolean; ready: boolean };

// Native playback is a single session. Finish submitted controls and close the
// previous stage before opening its replacement, even across tab remounts.
let stageCommands = Promise.resolve();
function queueStageCommand<T>(run: () => Promise<T>): Promise<T> {
  const command = stageCommands.then(run);
  stageCommands = command.then(() => undefined, () => undefined);
  return command;
}

/**
 * The playback session of the CURRENT project revision, with its transport and volume.
 * `retry` reopens it for the same revision.
 */
export function useStagePlayback({ dir, revision, seekRequest, onPosition }: {
  dir: string;
  /** Reopen the session when the revision changes (edit landed). */
  revision: number;
  seekRequest?: { ms: number; n: number } | null;
  onPosition?: (ms: number) => void;
}) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [meta, setMeta] = useState<PlaybackMeta | null>(null);
  const [state, setState] = useState<"loading" | "ready" | "error">("loading");
  const [error, setError] = useState<string | null>(null);
  const [volume, setVolume] = useState(1);
  const [muted, setMuted] = useState(false);
  /** Bumped by `retry` to reopen the playback session for the same revision. */
  const [attempt, setAttempt] = useState(0);
  const session = useRef<StageSession | null>(null);
  const drawing = useRef<StageSession | null>(null);

  const draw = useCallback(async (owner = session.current) => {
    if (!owner?.ready || session.current !== owner || drawing.current === owner) return;
    drawing.current = owner;
    try {
      const buf = await playbackFrame();
      const canvas = canvasRef.current;
      if (session.current === owner && canvas) drawFrame(canvas, buf);
    } finally {
      if (drawing.current === owner) drawing.current = null;
    }
  }, []);

  const apply = useCallback(
    (m: PlaybackMeta) => {
      setMeta(m);
      onPosition?.(m.position_ms);
    },
    [onPosition],
  );

  // Gain is process-wide in the native transport, so it survives session reopen.
  // A failed call leaves the previous gain in place; the stage keeps playing.
  const setGain = (gain: number) => {
    void playbackSetGain(gain).catch(() => undefined);
  };
  const onVolume = (v: number) => {
    setVolume(v);
    setMuted(false);
    setGain(v);
  };
  const toggleMute = () => {
    if (muted) {
      const restored = volume > 0 ? volume : 1;
      setVolume(restored);
      setMuted(false);
      setGain(restored);
    } else {
      setMuted(true);
      setGain(0);
    }
  };

  useLayoutEffect(() => {
    const owner: StageSession = { opened: false, ready: false };
    session.current = owner;
    setState("loading");
    setError(null);
    void queueStageCommand(async () => {
      if (session.current !== owner) return null;
      const meta = await playbackOpen({ dir, height: 720 });
      owner.opened = true;
      return meta;
    }).then(async (meta) => {
      if (!meta || session.current !== owner) return;
      owner.ready = true;
      apply(meta);
      setState("ready");
      await draw(owner);
    }).catch((e) => {
      if (session.current === owner) {
        owner.ready = false;
        setError(errorMessage(e));
        setState("error");
      }
    });
    return () => {
      if (session.current === owner) session.current = null;
      void queueStageCommand(async () => { if (owner.opened) await playbackClose(); }).catch(() => undefined);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [dir, revision, attempt]);

  useLayoutEffect(() => {
    const owner = session.current;
    if (!seekRequest || !owner?.ready) return;
    let live = true;
    const current = () => live && session.current === owner && owner.ready;
    void queueStageCommand(async () => current() ? playbackControl("seek", seekRequest.ms) : null)
      .then(async (meta) => {
        if (!meta || !current()) return;
        apply(meta);
        await draw(owner);
      })
      .catch((e) => { if (current()) setError(errorMessage(e)); });
    return () => { live = false; };
  }, [seekRequest, state, apply, draw]);

  // The session was rebuilt under a paused player (a colour grade changed): repaint.
  useEffect(() => {
    const owner = session.current;
    if (state !== "ready" || !owner?.ready) return;
    const repaint = () => void draw(owner).catch((e) => { if (session.current === owner) setError(errorMessage(e)); });
    window.addEventListener(PLAYBACK_REFRESHED, repaint);
    return () => window.removeEventListener(PLAYBACK_REFRESHED, repaint);
  }, [state, draw]);

  // Frame pump while playing.
  useEffect(() => {
    const owner = session.current;
    if (!owner?.ready || state !== "ready" || !meta?.playing) return;
    let live = true;
    const current = () => live && session.current === owner && owner.ready;
    const pump = async () => {
      while (current()) {
        try {
          await draw(owner);
        } catch (e) {
          if (current()) {
            owner.ready = false;
            setError(errorMessage(e));
            setState("error");
          }
          return;
        }
        if (!current()) return;
        const status = await playbackStatus().catch(() => null);
        if (!current() || !status) return;
        apply(status);
        if (!status.playing) return;
        await new Promise((resolve) => setTimeout(resolve, 8));
      }
    };
    void pump();
    return () => { live = false; };
  }, [state, meta?.playing, draw, apply]);

  const control = (cmd: string, value?: number, value2?: number) => {
    const owner = session.current;
    if (!owner?.ready) return;
    const current = () => session.current === owner && owner.ready;
    void queueStageCommand(async () => current() ? playbackControl(cmd, value, value2) : null)
      .then(async (meta) => {
        if (!meta || !current()) return;
        apply(meta);
        await draw(owner);
      })
      .catch((e) => { if (current()) setError(errorMessage(e)); });
  };

  const retry = () => setAttempt((n) => n + 1);
  const toggleLoop = () => control("loop", ...loopToggle(meta));

  return { canvasRef, meta, state, error, errorSummary: tidyPlaybackError(error), volume, muted, onVolume, toggleMute, retry, control, toggleLoop };
}
