/**
 * The colour grade of one clip: edits change a local draft and reach the engine on commit
 * (pointer-up, key-up, blur); discrete edits (add, remove, reset, select) commit at once.
 * Also loads the scopes of the frame at `atMs`. The host draws the controls and passes the words.
 */
import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";
import { errorMessage } from "../lib/engine.js";
import {
  colourGet,
  colourScopes,
  colourSet,
  playbackRefreshFinishing,
  type ColourCurveChannel,
  type ColourGetResult,
  type ColourGrade,
  type ColourHsl,
  type ColourScopes,
  type ColourWheel,
} from "../lib/media.js";
import {
  MAX_CURVE_POINTS,
  MAX_HSL_SECONDARIES,
  NEUTRAL_GRADE,
  NEUTRAL_WHEELS,
  addCurvePointInWidestGap,
  addHsl,
  applySavedColour,
  curveKeyDelta,
  curveOf,
  curvePointAt,
  insertCurvePoint,
  moveCurvePoint,
  nudgeCurvePoint,
  patchHsl,
  removeCurvePoint,
  removeHsl,
  saturationOf,
  setWheelChannel,
  setWheelMaster,
  storedColourGrade,
  wheelsOf,
  withCurve,
  writeWheel,
} from "./colour.js";

export function useColourGrade({ dir, sourceId, atMs }: { dir: string; sourceId: string; atMs: number }) {
  const [state, setState] = useState<ColourGetResult | null>(null);
  const [project, setProject] = useState(false);
  const [draft, setDraft] = useState<ColourGrade>(NEUTRAL_GRADE);
  const [channel, setChannel] = useState<ColourCurveChannel>("master");
  const [graded, setGraded] = useState(true);
  const [scopes, setScopes] = useState<ColourScopes | null>(null);
  const [scopeTick, setScopeTick] = useState(0);
  const [actionError, setActionError] = useState<string | null>(null);
  const [scopeError, setScopeError] = useState<string | null>(null);
  /** Synchronous copy of `draft` so pointer and key handlers never read a stale grade. */
  const draftRef = useRef<ColourGrade>(NEUTRAL_GRADE);
  /** JSON of the grade persisted for the current edit target; a commit must differ from it. */
  const savedKey = useRef("null");
  /** Bumped per commit and per mode switch; only the newest reply updates draft bookkeeping. */
  const seqRef = useRef(0);
  /** Index of the curve point being dragged, if any. */
  const dragRef = useRef<number | null>(null);

  // Load the grade table when the clip's source or project changes.
  useEffect(() => {
    let cancelled = false;
    seqRef.current += 1;
    setState(null);
    setActionError(null);
    colourGet({ dir })
      .then((r) => {
        if (cancelled) return;
        const editable = storedColourGrade(r, sourceId, false) ?? NEUTRAL_GRADE;
        draftRef.current = editable;
        setDraft(editable);
        savedKey.current = JSON.stringify(storedColourGrade(r, sourceId, false));
        setProject(false);
        setState(r);
      })
      .catch((e: unknown) => {
        if (!cancelled) setActionError(errorMessage(e));
      });
    return () => {
      cancelled = true;
    };
  }, [dir, sourceId]);

  // Scopes for the clip frame at `atMs`; debounced so trims and scrubs do not flood the engine.
  useEffect(() => {
    let cancelled = false;
    const timer = window.setTimeout(() => {
      colourScopes({ dir, source: sourceId, at_ms: atMs, graded })
        .then((r) => {
          if (cancelled) return;
          setScopes(r);
          setScopeError(null);
        })
        .catch((e: unknown) => {
          if (!cancelled) setScopeError(errorMessage(e));
        });
    }, 250);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [dir, sourceId, atMs, graded, scopeTick]);

  const setGrade = (next: ColourGrade) => {
    draftRef.current = next;
    setDraft(next);
  };

  const send = (grade: ColourGrade | null, toProject: boolean) => {
    const key = JSON.stringify(grade);
    if (key === savedKey.current) return;
    const seq = ++seqRef.current;
    setActionError(null);
    colourSet({ dir, source: toProject ? undefined : sourceId, grade })
      .then((r) => {
        // Every reply is the persisted truth for its own target, so it always lands.
        setState((prev) => (prev ? applySavedColour(prev, sourceId, toProject, r) : prev));
        // The preview decodes through the saved grade; rebuild it so it shows this one.
        void playbackRefreshFinishing(dir).catch(() => undefined);
        if (seq !== seqRef.current) return;
        savedKey.current = JSON.stringify(r.grade);
        if (!toProject && r.grade === null) setGrade(NEUTRAL_GRADE);
        setScopeTick((t) => t + 1);
      })
      .catch((e: unknown) => {
        if (seq === seqRef.current) setActionError(errorMessage(e));
      });
  };

  const commit = () => send(draftRef.current, project);
  const commitNow = (next: ColourGrade) => {
    setGrade(next);
    send(next, project);
  };

  const setMode = (toProject: boolean) => {
    if (!state || toProject === project) return;
    seqRef.current += 1;
    setActionError(null);
    setProject(toProject);
    setGrade(storedColourGrade(state, sourceId, toProject) ?? NEUTRAL_GRADE);
    savedKey.current = JSON.stringify(storedColourGrade(state, sourceId, toProject));
  };

  const pointFrom = (e: ReactPointerEvent<Element>) =>
    curvePointAt(e.currentTarget.getBoundingClientRect(), e.clientX, e.clientY);
  const removePoint = (i: number) => commitNow(removeCurvePoint(draftRef.current, channel, i));
  const points = curveOf(draft, channel);
  const hsl = draft.hsl ?? [];
  const hasOwn = (state ? storedColourGrade(state, sourceId, false) : null) !== null;

  return {
    loading: state === null && actionError === null,
    loaded: state !== null,
    hdrUnavailable: state?.capabilities?.hdr_to_sdr === false,
    /** The controls edit the project grade, not this clip's. */
    project,
    toggleProject: () => setMode(!project),
    /** This clip has a grade of its own. */
    hasOwn,
    clearOwnGrade: () => send(null, false),
    error: actionError ?? scopeError,
    commit,
    wheels: wheelsOf(draft),
    setWheelChannel: (k: ColourWheel, i: number, v: number) => setGrade(setWheelChannel(draftRef.current, k, i, v)),
    setWheelMaster: (k: ColourWheel, v: number) => setGrade(setWheelMaster(draftRef.current, k, v)),
    resetWheel: (k: ColourWheel) => commitNow(writeWheel(draftRef.current, k, NEUTRAL_WHEELS[k])),
    channel,
    setChannel,
    points,
    canAddPoint: points.length < MAX_CURVE_POINTS,
    /** Pointer down on empty curve space adds a point and starts dragging it. */
    onCurveDown: (e: ReactPointerEvent<Element>) => {
      const added = insertCurvePoint(draftRef.current, channel, pointFrom(e));
      if (!added) return;
      dragRef.current = added.index;
      e.currentTarget.setPointerCapture(e.pointerId);
      setGrade(added.grade);
    },
    onCurveMove: (e: ReactPointerEvent<Element>) => {
      const i = dragRef.current;
      if (i === null) return;
      setGrade(moveCurvePoint(draftRef.current, channel, i, pointFrom(e)));
    },
    onCurveUp: () => {
      if (dragRef.current === null) return;
      dragRef.current = null;
      commit();
    },
    onPointDown: (i: number, e: ReactPointerEvent<Element>) => {
      e.stopPropagation();
      dragRef.current = i;
      e.currentTarget.setPointerCapture(e.pointerId);
    },
    /** Delete removes the point; arrows nudge the draft (commit on key-up). */
    onPointKey: (i: number, e: ReactKeyboardEvent<Element>) => {
      if (e.key === "Delete" || e.key === "Backspace") {
        e.preventDefault();
        removePoint(i);
        return;
      }
      const delta = curveKeyDelta(e.key);
      if (!delta) return;
      e.preventDefault();
      const next = nudgeCurvePoint(draftRef.current, channel, i, delta.dx, delta.dy);
      if (next) setGrade(next);
    },
    removePoint,
    addPoint: () => {
      const next = addCurvePointInWidestGap(draftRef.current, channel);
      if (next) commitNow(next);
    },
    resetCurve: () => commitNow(withCurve(draftRef.current, channel, [])),
    hsl,
    canAddHsl: hsl.length < MAX_HSL_SECONDARIES,
    patchHsl: (i: number, patch: Partial<ColourHsl>, now: boolean) => {
      const next = patchHsl(draftRef.current, i, patch);
      if (now) commitNow(next);
      else setGrade(next);
    },
    addHsl: () => {
      const next = addHsl(draftRef.current);
      if (next) commitNow(next);
    },
    removeHsl: (i: number) => commitNow(removeHsl(draftRef.current, i)),
    saturation: saturationOf(draft),
    setSaturation: (v: number) => setGrade({ ...draftRef.current, saturation: v }),
    /** Scopes follow the graded picture or the source one. */
    graded,
    setGraded,
    scopes,
  };
}
