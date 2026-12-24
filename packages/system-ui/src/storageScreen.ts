import { useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { squarify } from "./chart.js";
import { shortPath } from "./cleanupScreen.js";
import { systemHost } from "./host.js";
import { api, bytes, isStale, isWindows, ago, type CleanupFinding, type CleanupReport, type FileIdentity, type Folder, type Growth, type HealthReport, type Inspect, type ChangedRange, type InterruptedScan, type Row, type Volume } from "./api.js";
import { readKept, writeKept } from "./kept.js";
import { dateLocale, useSystemLabels } from "./labels.js";
import { baseName, parentPath } from "./paths.js";
import { upTo } from "./views/storageEstimate.js";
import { clearVisibleInterval, visibleInterval } from "./visible.js";

export const VISIBLE_GROUPS = 6;
export const VISIBLE_NOTES = 3;

export type Pane = "findings" | "folders" | "changes" | "duplicates";

export interface Group {
  key: string;
  label: string;
  items: CleanupFinding[];
  bytes: number;
  partial: boolean;
  risk: "safe" | "review";
  reason: string;
  discovered: boolean;
}

let cachedReport: CleanupReport | null = null;

const SNAPSHOT_SECS = 6 * 60 * 60;
const isOld = (secs: number) => Date.now() / 1000 - secs > SNAPSHOT_SECS;

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/** What a note is about: a command to run, something in use, or plain information. */
export function noteKind(f: Pick<CleanupFinding, "action" | "reason">): "command" | "active" | "info" {
  const text = `${f.action} ${f.reason}`.toLowerCase();
  if (text.includes("xcrun") || text.includes("terminal") || text.includes("command")) return "command";
  return text.includes("in use") || text.includes("running") ? "active" : "info";
}

export const compressible = (path: string): boolean => /\.(jpe?g|png|mp4|m4v|mov)$/i.test(path);

/** The largest rows that take space, each with its treemap tile. */
export function treemapTiles(rows: readonly Row[], width: number, height: number, limit = 40) {
  const items = rows.filter((r) => r.bytes > 0).slice(0, limit);
  const tiles = squarify(items.map((r) => r.bytes), width, height);
  return items.map((row, i) => ({ row, tile: tiles[i] }));
}

/**
 * The name to draw on a tile: cut to the characters that fit, or null when the tile is not larger than
 * `minWidth` by `minHeight` or holds three characters or fewer. `charWidth` and `padding` describe the host's font.
 */
export function tileLabel(name: string, tile: { w: number; h: number }, fit: { charWidth: number; padding: number; minWidth: number; minHeight: number }): string | null {
  const chars = Math.floor((tile.w - fit.padding) / fit.charWidth);
  if (!(tile.w > fit.minWidth && tile.h > fit.minHeight && chars > 3)) return null;
  return name.length > chars ? `${name.slice(0, chars - 1)}…` : name;
}

/** Allocated minus logical size when it is at least a megabyte, and the row's percentage of its folder. */
export function sizeFacts(row: Row, info: Inspect | null, parentBytes: number | null) {
  const difference = info?.logical_bytes == null ? 0 : row.bytes - info.logical_bytes;
  return {
    difference: Math.abs(difference) >= 1_000_000 ? difference : null,
    share: parentBytes ? (row.bytes / parentBytes) * 100 : null,
  };
}

export const actionable = (r: Row) => !r.summary;

/** Only a volume that answers can be picked. */
export const selectableVolume = (v: Pick<Volume, "state">): boolean => v.state === "ok";

/** A row's share of the listed total, in percent. */
export const rowShare = (row: Pick<Row, "bytes">, total: number): number => (row.bytes / total) * 100;

/** The share of a volume in use, 0 to 1; null when its size is not known. */
export const usedFraction = (v: Pick<Volume, "total_bytes" | "available_bytes">): number | null =>
  v.total_bytes != null && v.available_bytes != null && v.total_bytes > 0 ? 1 - v.available_bytes / v.total_bytes : null;

/** A row's or a folder's percentage as it reads: whole, and "<1%" for anything smaller. */
export const shareText = (percent: number): string => (percent >= 1 ? `${Math.round(percent)}%` : "<1%");

/** What to say about how a folder was scanned. Nothing while search results are listed. */
export function folderNotes(folder: Pick<Folder, "needs_access" | "incomplete" | "limited"> | null, access: string | null, searching: boolean) {
  const shown = searching ? null : folder;
  const askAccess = !!shown?.needs_access && access !== null && access !== "granted";
  return {
    askAccess,
    partlyUnread: !!shown?.incomplete && !askAccess,
    limited: !!shown && !shown.needs_access && shown.limited,
  };
}

/** The modified time a row already carries, shown until the item has been read; null once the read answers. */
export const listedModified = (row: Pick<Row, "modified" | "is_dir">, read: boolean): { at: number; newestInside: boolean } | null =>
  read || !row.modified ? null : { at: row.modified, newestInside: row.is_dir };

/** Opens a row's menu; a row that takes no action gets no menu at all, not the system's. */
export function openRowMenu<E extends { preventDefault(): void }>(event: E, row: Row, open: (event: E, row: Row) => void): void {
  if (actionable(row)) open(event, row);
  else event.preventDefault();
}

/** For a button inside a row: its keys and double clicks stay with it, and the arrows still move through the list. */
export const rowButtonHandlers = {
  onKeyDown: (e: Pick<ReactKeyboardEvent, "key" | "stopPropagation">) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") e.stopPropagation();
  },
  onDoubleClick: (e: { stopPropagation(): void }) => e.stopPropagation(),
};

const mountFor = (root: string, list: Volume[]) =>
  list.find((v) => !v.internal && v.mount_point === root)?.mount_point ?? "/";

export const onNetwork = (path: string, list: Volume[]) =>
  list.some((v) => {
    if (v.kind !== "network") return false;
    const root = v.mount_point.replace(/[\\/]+$/, "");
    return path === root || path.startsWith(`${root}/`) || path.startsWith(`${root}\\`);
  });

function groupFindings(list: CleanupFinding[]): Group[] {
  const map = new Map<string, Group>();
  for (const f of list) {
    let g = map.get(f.rule_id);
    if (!g) {
      const label = f.rule_name || f.name;
      g = { key: f.rule_id, label, items: [], bytes: 0, partial: false, risk: "safe", reason: f.reason, discovered: f.name.startsWith(`${label} · `) };
      map.set(f.rule_id, g);
    }
    g.items.push(f);
    g.bytes += f.bytes;
    g.partial ||= f.partial;
    if (f.risk !== "safe") g.risk = "review";
  }
  return [...map.values()].sort((a, b) => b.bytes - a.bytes);
}

type KindFilter = "all" | "folders" | "apps" | "documents" | "images" | "video" | "audio" | "archives" | "code" | "other";

const KIND_FILTERS: KindFilter[] = ["all", "folders", "documents", "images", "video", "audio", "archives", "code", "apps", "other"];

const FILE_KINDS: [KindFilter, string[]][] = [
  ["apps", ["dmg", "pkg", "exe", "msi"]],
  ["documents", ["pdf", "doc", "docx", "pages", "rtf", "txt", "md", "odt", "xls", "xlsx", "numbers", "csv", "ppt", "pptx", "key", "epub"]],
  ["images", ["jpg", "jpeg", "png", "gif", "heic", "heif", "tif", "tiff", "webp", "svg", "bmp", "raw", "cr2", "dng", "psd"]],
  ["video", ["mov", "mp4", "m4v", "mkv", "avi", "webm", "mpg", "mpeg"]],
  ["audio", ["mp3", "m4a", "wav", "flac", "aac", "aiff", "ogg"]],
  ["archives", ["zip", "tar", "gz", "tgz", "bz2", "xz", "7z", "rar", "iso"]],
  ["code", ["js", "jsx", "ts", "tsx", "rs", "swift", "py", "go", "java", "kt", "c", "h", "cpp", "hpp", "cs", "rb", "php", "sh", "json", "yaml", "yml", "toml", "html", "css", "scss", "xml", "sql"]],
];

type SizeKey = "any" | "over100Mb" | "over1Gb" | "over10Gb";

const SIZE_FILTERS: { value: number; key: SizeKey }[] = [
  { value: 0, key: "any" },
  { value: 100_000_000, key: "over100Mb" },
  { value: 1_000_000_000, key: "over1Gb" },
  { value: 10_000_000_000, key: "over10Gb" },
];

type ChangedFilter = "any" | "week" | "month" | "year" | "older";

const CHANGED_FILTERS: ChangedFilter[] = ["any", "week", "month", "year", "older"];

const DAY_SECONDS = 86_400;

function changedRange(filter: ChangedFilter, now: number): ChangedRange | null {
  switch (filter) {
    case "week": return { since: now - 7 * DAY_SECONDS };
    case "month": return { since: now - 30 * DAY_SECONDS };
    case "year": return { since: now - 365 * DAY_SECONDS };
    case "older": return { before: now - 365 * DAY_SECONDS };
    default: return null;
  }
}

function kindFilterOf(r: Row): KindFilter {
  if (r.is_dir) return r.name.toLowerCase().endsWith(".app") ? "apps" : "folders";
  const dot = r.name.lastIndexOf(".");
  const ext = dot > 0 ? r.name.slice(dot + 1).toLowerCase() : "";
  for (const [kind, exts] of FILE_KINDS) {
    if (exts.includes(ext)) return kind;
  }
  return "other";
}

const SEARCH_LIMIT = 100;
const KEPT_SELECTED = "storage.selected";

const PREVIEW_TYPES: Record<string, string> = { png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp" };
const previewType = (path: string) => PREVIEW_TYPES[/\.([^./\\]+)$/.exec(path)?.[1]?.toLowerCase() ?? ""];

/** One file row's preview: the MIME type it previews as and the object URL once the engine has read it. */
export function useItemPreview(row: Row, network: boolean) {
  const type = row.is_dir || network ? undefined : previewType(row.path);
  const [loaded, setLoaded] = useState<{ path: string; url: string | null; reason: string | null } | null>(null);
  useEffect(() => {
    if (!type) return;
    let live = true;
    let url: string | null = null;
    api
      .storagePreview(row.path)
      .then((buffer) => {
        if (!live) return;
        url = URL.createObjectURL(new Blob([buffer], { type }));
        setLoaded({ path: row.path, url, reason: null });
      })
      .catch((e) => live && setLoaded({ path: row.path, url: null, reason: String(e) }));
    return () => {
      live = false;
      if (url) URL.revokeObjectURL(url);
      setLoaded(null);
    };
  }, [row.path, type]);
  const current = loaded?.path === row.path ? loaded : null;
  return { type, previewable: previewType(row.path), current };
}

export function useStorageScreen({ autoScan = true, scanOn = true }: { autoScan?: boolean; scanOn?: boolean }) {
  const t = useSystemLabels();
  const TRASH = isWindows ? t.storage.recycleBin : t.storage.trash;
  const [volumes, setVolumes] = useState<Volume[]>([]);
  const [active, setActive] = useState<string>("/");
  const [folder, setFolder] = useState<Folder | null>(null);
  const [access, setAccess] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    api.fullDiskAccessStatus().then((value) => live && setAccess(value)).catch(() => live && setAccess("unknown"));
    return () => {
      live = false;
    };
  }, [folder?.scanned_at]);
  const [results, setResults] = useState<Row[] | null>(null);
  const [searchSource, setSearchSource] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [growth, setGrowth] = useState<Growth | null>(null);
  const [report, setReport] = useState<CleanupReport | null>(cachedReport);
  const [showAll, setShowAll] = useState(false);
  const [showNotes, setShowNotes] = useState(false);
  const [pane, setPane] = useState<Pane>("findings");
  const [health, setHealth] = useState<HealthReport | null>(null);
  const [healthOpen, setHealthOpen] = useState<string | null>(null);
  const [openGroups, setOpenGroups] = useState<Set<string>>(new Set());
  const [pending, setPending] = useState<{ label: string; items: CleanupFinding[] } | null>(null);
  const [itemTrash, setItemTrash] = useState<{ row: Row; id: FileIdentity } | null>(null);
  const [itemMove, setItemMove] = useState<{ row: Row; id: FileIdentity; destination: string; target: string } | null>(null);
  const [undo, setUndo] = useState<{ id: string; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [scanning, setScanning] = useState(false);
  const [opening, setOpening] = useState(true);
  const [findingsBusy, setFindingsBusy] = useState(false);
  const scanToken = useRef(0);
  const alive = useRef(true);
  const [error, setError] = useState<string | null>(null);
  const [interrupted, setInterrupted] = useState<InterruptedScan | null>(null);
  const [compressOn, setCompressOn] = useState(false);
  const [compressNote, setCompressNote] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const keptSelection = useRef<{ folder: string; path: string } | null>(readKept<{ folder: string; path: string }>(KEPT_SELECTED));
  const [inspect, setInspect] = useState<{ path: string; data: Inspect | null; error: string | null } | null>(null);
  const [kindFilter, setKindFilter] = useState<KindFilter>("all");
  const [minSize, setMinSize] = useState(0);
  const [changedFilter, setChangedFilter] = useState<ChangedFilter>("any");
  const [searchUndated, setSearchUndated] = useState(0);
  const [searchRefresh, setSearchRefresh] = useState(0);
  const queryNow = useRef(query);
  useEffect(() => {
    queryNow.current = query;
  }, [query]);
  const hasDates = folder?.has_dates === true;

  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await work();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const refreshFindings = () => {
    setFindingsBusy(true);
    api
      .cleanupScan()
      .then((r) => {
        cachedReport = r;
        setReport(r);
      })
      .catch(() => {})
      .finally(() => setFindingsBusy(false));
  };

  const loadFindings = (force = false) => {
    if (cachedReport) {
      setReport(cachedReport);
      if (force || (autoScan && isStale(cachedReport.scanned_at))) refreshFindings();
      return;
    }
    api
      .cleanupCached()
      .then((saved) => {
        if (saved && !cachedReport) {
          cachedReport = saved;
          setReport(saved);
        }
        if (force || (autoScan && (!saved || isStale(saved.scanned_at)))) refreshFindings();
      })
      .catch(() => { if (autoScan || force) refreshFindings(); });
  };

  const isInternal = (mount: string, list: Volume[]) => {
    const volume = list.find((v) => v.mount_point === mount);
    return !volume || volume.internal;
  };

  const show = (f: Folder, list: Volume[]) => {
    const external = list.find((v) => !v.internal && v.mount_point === f.root);
    const mount = external ? external.mount_point : (list.find((v) => v.internal)?.mount_point ?? "/");
    setActive(mount);
    setFolder(f);
    if (external) {
      setGrowth(null);
    } else {
      api.growth().then(setGrowth).catch(() => setGrowth(null));
      loadFindings();
    }
  };

  const scanVolume = async (mount: string, list: Volume[] = volumes) => {
    const token = ++scanToken.current;
    setActive(mount);
    setQuery("");
    setError(null);
    setScanning(true);
    try {
      const f = await api.scan(isInternal(mount, list) ? undefined : mount);
      if (token !== scanToken.current || !alive.current) return;
      show(f, list);
      setScanning(false);
    } catch (e) {
      if (token !== scanToken.current || !alive.current) return;
      setScanning(false);
      if (!String(e).includes("cancelled")) setError(String(e));
    }
  };

  const chooseVolume = (mount: string) => {
    if (scanOn && volumes.find((v) => v.mount_point === mount)?.kind !== "network") {
      scanVolume(mount);
      return;
    }
    setActive(mount);
    setFolder(null);
    setResults(null);
    setSelected(null);
    setQuery("");
    setError(null);
    if (scanOn) return;
    const token = ++scanToken.current;
    api.lastScan().then((saved) => {
      if (!saved || token !== scanToken.current || !alive.current) return;
      const external = volumes.find((v) => !v.internal && v.mount_point === saved.root);
      const savedMount = external?.mount_point ?? volumes.find((v) => v.internal)?.mount_point ?? "/";
      if (savedMount === mount) show(saved, volumes);
    }).catch((e) => setError(String(e)));
  };

  const follow = async (list: Volume[]) => {
    const token = ++scanToken.current;
    setScanning(true);
    for (;;) {
      await sleep(1500);
      if (token !== scanToken.current || !alive.current) return;
      const status = await api.scanStatus().catch(() => null);
      if (status && !status.running) break;
    }
    const f = await api.lastScan().catch(() => null);
    if (token !== scanToken.current || !alive.current) return;
    if (f) show(f, list);
    setScanning(false);
  };

  // Read on opening and after every scan: a scan the engine lost to its memory limit leaves no error
  // of its own. The engine may still be restarting, so a failed read is tried again.
  useEffect(() => {
    if (scanning) return;
    let live = true;
    (async () => {
      for (let attempt = 0; attempt < 10 && live; attempt++) {
        const status = await api.scanStatus().catch(() => null);
        if (status) {
          if (live) setInterrupted(status.interrupted ?? null);
          return;
        }
        await sleep(3000);
      }
    })();
    return () => {
      live = false;
    };
  }, [scanning]);

  const open = (path: string) => run(async () => setFolder(await api.children(path)));

  const showInFinder = (path: string) => api.finderOpen(path).catch((e) => setError(String(e)));
  const copyText = (text: string) => navigator.clipboard.writeText(text).catch((e) => setError(t.storage.couldNotCopy(String(e))));
  const dropRow = (path: string) => {
    if (selected === path) setSelected(null);
    if (results) setResults(results.filter((r) => r.path !== path));
    else setFolder((f) => (f ? { ...f, rows: f.rows.filter((r) => r.path !== path) } : f));
  };
  const forgetScanItem = (path: string) => api.dropScanItem(path).catch((e) => setError(String(e)));
  useEffect(() => {
    api.mediaCompressStatus().then((s) => setCompressOn(s.enabled)).catch(() => setCompressOn(false));
  }, [selected]);
  const compressItem = (row: Row) =>
    run(async () => {
      setCompressNote(null);
      const done = await api.mediaCompress(row.path);
      setCompressNote(t.storage.savedCopy(bytes(done.saved_bytes), shortPath(done.output), bytes(done.output_bytes)));
    });
  const askTrash = (row: Row) => run(async () => setItemTrash({ row, id: await api.fileIdentity(row.path) }));
  const confirmItemTrash = () => {
    const pending = itemTrash;
    if (!pending) return;
    setItemTrash(null);
    run(async () => {
      try {
        await api.fileTrash(pending.row.path, pending.id);
        dropRow(pending.row.path);
        await forgetScanItem(pending.row.path);
      } finally {
        api.volumes().then(setVolumes).catch(() => {});
      }
    });
  };
  const finishMove = async (row: Row, id: FileIdentity, destination: string, copyAcrossVolumes: boolean) => {
    try {
      await api.fileMove(row.path, id, destination, copyAcrossVolumes);
      dropRow(row.path);
      await forgetScanItem(row.path);
    } finally {
      api.volumes().then(setVolumes).catch(() => {});
    }
  };
  const moveItem = (row: Row) =>
    run(async () => {
      const id = await api.fileIdentity(row.path);
      const destination = await api.fileChooseFolder();
      if (!destination) return;
      const plan = await api.fileMovePlan(row.path, id, destination);
      if (plan.same_volume) await finishMove(row, id, destination, false);
      else setItemMove({ row, id, destination, target: plan.target });
    });
  const confirmItemMove = () => {
    const pending = itemMove;
    if (!pending) return;
    setItemMove(null);
    run(() => finishMove(pending.row, pending.id, pending.destination, true));
  };
  const selectRow = (row: Row) => {
    if (actionable(row)) setSelected(row.path);
  };
  /** A double click: a listed folder opens, anything else shows in the file manager. */
  const activateRow = (row: Row) => {
    if (!actionable(row)) return;
    if (row.is_dir && !results) open(row.path);
    else showInFinder(row.path);
  };
  const onRowKey = (e: ReactKeyboardEvent, row: Row) => {
    if (!actionable(row)) return;
    const command = isWindows ? e.ctrlKey && !e.altKey && !e.metaKey : e.metaKey && !e.altKey && !e.ctrlKey;
    if (command && e.key.toLowerCase() === "c") {
      e.preventDefault();
      copyText(row.path);
    } else if (e.key === "Enter") {
      e.preventDefault();
      showInFinder(row.path);
    } else if (command && e.key === "Backspace") {
      e.preventDefault();
      askTrash(row);
    }
  };

  useEffect(() => {
    alive.current = true;
    (async () => {
      const list = await api.volumes().catch(() => [] as Volume[]);
      if (!alive.current) return;
      setVolumes(list);
      const status = await api.scanStatus().catch(() => null);
      if (!alive.current) return;
      if (status?.running) {
        const root = status.running_root;
        const external = list.find((v) => !v.internal && v.mount_point === root);
        setActive(external ? external.mount_point : (list.find((v) => v.internal)?.mount_point ?? "/"));
        setOpening(false);
        follow(list);
        return;
      }
      const saved = await api.lastScan().catch(() => null);
      if (!alive.current) return;
      setOpening(false);
      if (saved) {
        show(saved, list);
        const old = status?.live_refresh === false ? isOld(saved.scanned_at) : isStale(saved.scanned_at);
        if (old && autoScan && scanOn && !onNetwork(saved.root, list)) scanVolume(mountFor(saved.root, list), list);
      } else if (autoScan && scanOn) {
        scanVolume("/", list);
      }
    })();
    return () => {
      alive.current = false;
    };
  }, []);

  const openFolder = useRef<Folder | null>(null);
  useEffect(() => {
    openFolder.current = folder;
  }, [folder]);

  useEffect(() => {
    const within = (path: string, dir: string) => {
      const base = dir.replace(/[\\/]+$/, "");
      return path === dir || path === base || path.startsWith(`${base}/`) || path.startsWith(`${base}\\`);
    };
    let timer: ReturnType<typeof setTimeout> | null = null;
    let searchTimer: ReturnType<typeof setTimeout> | null = null;
    let disposed = false;
    let unlisten: (() => void) | null = null;
    const reread = () => {
      timer = null;
      const current = openFolder.current;
      if (!current) return;
      api
        .children(current.path)
        .then((f) => {
          if (!disposed && openFolder.current?.path === current.path) setFolder(f);
        })
        .catch(() => {});
    };
    void systemHost().subscribe("storage-updated", (event) => {
      if (queryNow.current.trim().length >= 2) {
        if (searchTimer != null) clearTimeout(searchTimer);
        searchTimer = setTimeout(() => setSearchRefresh((n) => n + 1), 1000);
      }
      const current = openFolder.current;
      if (!current) return;
      const { folders, stale } = event.payload;
      if (!stale && !folders.some((p) => within(p, current.path))) return;
      if (timer != null) clearTimeout(timer);
      timer = setTimeout(reread, 1000);
    })
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch((e) => {
        if (!disposed) setError(t.storage.refreshWatchFailed(String(e)));
      });
    return () => {
      disposed = true;
      if (timer != null) clearTimeout(timer);
      if (searchTimer != null) clearTimeout(searchTimer);
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    if (!folder || query.trim().length < 2) {
      setResults(null);
      setSearchSource(null);
      setSearchUndated(0);
      return;
    }
    const handle = setTimeout(() => {
      const range = hasDates ? changedRange(changedFilter, Math.floor(Date.now() / 1000)) : null;
      api
        .searchChanged(query.trim(), minSize > 0 ? minSize : undefined, range ?? undefined, SEARCH_LIMIT)
        .then((r) => {
          setResults(r.rows);
          setSearchSource(r.source ?? null);
          setSearchUndated(r.undated);
        })
        .catch((e) => setError(String(e)));
    }, 200);
    return () => clearTimeout(handle);
  }, [query, folder, minSize, changedFilter, hasDates, searchRefresh]);

  useEffect(() => {
    if (keptSelection.current) {
      if (!selected) return;
      keptSelection.current = null;
    }
    writeKept(KEPT_SELECTED, selected && folder ? { folder: folder.path, path: selected } : null);
  }, [selected, folder?.path]);
  const keptOpened = useRef(false);
  useEffect(() => {
    const kept = keptSelection.current;
    if (kept && folder) {
      if (folder.path === kept.folder) {
        keptSelection.current = null;
        setSelected(kept.path);
        return;
      }
      const base = folder.path;
      const below = kept.folder.startsWith(base) && (base.endsWith("/") || base.endsWith("\\") || /^[\\/]/.test(kept.folder.slice(base.length)));
      if (below && !keptOpened.current) {
        keptOpened.current = true;
        api.children(kept.folder).then(
          (f) => {
            if (alive.current && keptSelection.current === kept) setFolder(f);
          },
          () => {
            if (keptSelection.current === kept) keptSelection.current = null;
          },
        );
        setSelected(null);
        return;
      }
      keptSelection.current = null;
    }
    setSelected(null);
  }, [folder?.path, folder?.scanned_at]);

  useEffect(() => {
    if (!selected) {
      setInspect(null);
      return;
    }
    let live = true;
    setInspect(null);
    api
      .storageInspect(selected)
      .then((data) => live && setInspect({ path: selected, data, error: null }))
      .catch((e) => live && setInspect({ path: selected, data: null, error: String(e) }));
    return () => {
      live = false;
    };
  }, [selected]);

  useEffect(() => {
    const mounts = volumes.filter((v) => !v.disk_image && v.kind === "local").map((v) => v.mount_point);
    if (mounts.length === 0) return;
    const run = () => api.driveHealth(mounts).then(setHealth).catch(() => {});
    run();
    const handle = visibleInterval(run, 60_000);
    return () => clearVisibleInterval(handle);
  }, [volumes]);

  const crumbs = useMemo(() => {
    if (!folder) return [];
    const parts: { name: string; path: string }[] = [];
    let path = folder.path;
    while (path && path.length >= folder.root.length) {
      parts.unshift({ name: path === folder.root ? folder.root_label : baseName(path) || path, path });
      let parent = parentPath(path);
      // A share's root is written with its closing backslash.
      if (`${parent}\\` === folder.root) parent = folder.root;
      if (path === folder.root || parent === path) break;
      path = parent;
    }
    return parts;
  }, [folder]);

  const eligible = useMemo(
    () => (report?.findings ?? []).filter((f) => f.eligible).sort((a, b) => b.bytes - a.bytes),
    [report],
  );
  const others = (report?.findings ?? []).filter((f) => !f.eligible && f.bytes > 0).sort((a, b) => b.bytes - a.bytes);
  const pickedPane = useRef(false);
  useEffect(() => {
    if (!pickedPane.current && report && eligible.length === 0) setPane("folders");
  }, [report, eligible.length]);
  const safeItems = eligible.filter((f) => f.risk === "safe");
  const freeable = report ? report.safe_bytes + report.review_bytes : 0;
  const groups = useMemo(() => groupFindings(eligible), [eligible]);
  const shown = showAll ? groups : groups.slice(0, VISIBLE_GROUPS);
  const notes = showNotes ? others : others.slice(0, VISIBLE_NOTES);
  const toggleGroup = (key: string) =>
    setOpenGroups((prev) => {
      const next = new Set(prev);
      if (!next.delete(key)) next.add(key);
      return next;
    });
  const internalActive = volumes.find((v) => v.mount_point === active)?.internal ?? active === "/";

  const confirmMove = () =>
    run(async () => {
      const items = pending?.items ?? [];
      setPending(null);
      const result = await api.cleanupApply(items);
      if (result.activity_id) {
        setUndo({
          id: result.activity_id,
          text: `${t.storage.movedToTrash(TRASH, upTo(t, result.moved_bytes), result.skipped.length ? t.storage.skippedCount(result.skipped.length) : "")} ${t.storage.trashFreesNothing(TRASH)}`,
        });
      } else if (result.skipped.length) {
        setError(result.skipped.map((s) => `${shortPath(s.path)}: ${s.reason}`).join("\n"));
      }
      api.volumes().then(setVolumes).catch(() => {});
      loadFindings(true);
    });

  const undoMove = () =>
    run(async () => {
      if (!undo) return;
      const result = await api.cleanupRestore(undo.id);
      setUndo(null);
      if (result.skipped.length) setError(result.skipped.map((s) => `${shortPath(s.path)}: ${s.reason}`).join("\n"));
      loadFindings(true);
    });

  const installers = volumes.filter((v) => v.disk_image);
  const [ejecting, setEjecting] = useState<string | null>(null);
  const [ejectError, setEjectError] = useState<string | null>(null);
  const eject = async (v: Volume) => {
    setEjecting(v.mount_point);
    setEjectError(null);
    try {
      await api.eject(v.mount_point);
    } catch (e) {
      setEjectError(`${v.name}: ${String(e)}`);
    }
    setEjecting(null);
    api.volumes().then(setVolumes).catch(() => {});
  };

  const kindOptions = KIND_FILTERS.map((value) => ({ value, label: t.storage.kindLabels[value] }));
  const sizeOptions = SIZE_FILTERS.map((s) => ({ value: String(s.value), label: t.storage.sizeFilters[s.key] }));
  const changedOptions = CHANGED_FILTERS.map((value) => ({ value, label: t.storage.changedFilters[value] }));

  const openFullDiskAccess = () => api.openFullDiskAccess();
  const allRows = results ?? folder?.rows ?? [];
  const changed: ChangedFilter = hasDates ? changedFilter : "any";
  const filtersOn = kindFilter !== "all" || minSize > 0 || changed !== "any";
  const listRange = results ? null : changedRange(changed, Math.floor(Date.now() / 1000));
  let listUndated = 0;
  const rows = filtersOn
    ? allRows.filter((r) => {
        if (r.summary || (kindFilter !== "all" && kindFilterOf(r) !== kindFilter) || r.bytes <= minSize) return false;
        if (!listRange) return true;
        const modified = r.modified ?? 0;
        if (modified === 0) {
          listUndated += 1;
          return false;
        }
        return (listRange.since === undefined || modified >= listRange.since) && (listRange.before === undefined || modified < listRange.before);
      })
    : allRows;
  const undated = changed === "any" ? 0 : results ? searchUndated : listUndated;
  const largest = Math.max(1, ...rows.map((r) => r.bytes));
  const total = Math.max(1, allRows.reduce((sum, r) => sum + r.bytes, 0));
  const selectedRow = selected ? (allRows.find((r) => r.path === selected) ?? null) : null;
  const selectedInfo = inspect && selectedRow && inspect.path === selectedRow.path ? inspect : null;

  const onListKey = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(e.key)) return;
    const items = rows.filter(actionable);
    if (items.length === 0) return;
    e.preventDefault();
    const at = items.findIndex((r) => r.path === selected);
    const last = items.length - 1;
    const next =
      e.key === "Home" ? 0
      : e.key === "End" ? last
      : e.key === "ArrowDown" ? Math.min(at + 1, last)
      : Math.max(at - 1, 0);
    const target = items[next];
    setSelected(target.path);
    Array.from(e.currentTarget.querySelectorAll<HTMLElement>(".st-row")).find((el) => el.dataset.path === target.path)?.focus();
  };
  const onViewKey = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Escape" && selected && !itemTrash && !itemMove && !pending) {
      e.preventDefault();
      setSelected(null);
    }
  };
  const clearFilters = () => {
    setKindFilter("all");
    setMinSize(0);
    setChangedFilter("any");
  };

  const volumeList = volumes.filter((v) => !v.disk_image);
  const localList = volumeList.filter((v) => v.kind === "local");
  const networkList = volumeList.filter((v) => v.kind === "network");
  const activeVolume = volumeList.find((v) => v.mount_point === active);
  const card = health?.drives.find((d) => d.mount === active);
  const healthShown = healthOpen === active;
  const toolAvailable = health?.tool_available ?? true;
  const scanText =
    folder && scanning
      ? `${t.storage.updated(ago(folder.scanned_at, t.api, dateLocale()))} · ${t.storage.refreshing}`
      : scanning
        ? t.storage.scanning
        : folder
          ? `${t.storage.updated(ago(folder.scanned_at, t.api, dateLocale()))}${folder.from_snapshot ? t.storage.savedSuffix : ""}`
          : "";
  const scopeText = internalActive ? t.storage.homeFolder : t.storage.wholeDrive;
  const changes = growth?.available ? [...growth.grown, ...growth.shrunk] : [];
  const openFromChange = (path: string) => {
    setPane("folders");
    open(path);
  };
  const rescanBlocked = busy || scanning || !scanOn || activeVolume?.state === "not responding";
  /** A network volume is not scanned by itself: the notice says so, or that it does not answer. */
  const networkNotice = scanOn && activeVolume?.kind === "network" && !scanning && !folder ? { answering: activeVolume.state === "ok" } : null;
  const scanNotes = folderNotes(folder, access, results !== null);
  const headline = !report ? t.storage.headlineLooking : freeable > 0 ? t.storage.eligibleToMove(upTo(t, freeable)) : t.storage.nothingToClear;
  return {
    volumes,
    active,
    folder,
    access,
    results,
    searchSource,
    query,
    setQuery,
    growth,
    report,
    showAll,
    setShowAll,
    showNotes,
    setShowNotes,
    pane,
    setPane,
    health,
    setHealthOpen,
    openGroups,
    pending,
    setPending,
    itemTrash,
    setItemTrash,
    itemMove,
    setItemMove,
    undo,
    busy,
    scanning,
    opening,
    findingsBusy,
    error,
    interrupted,
    compressOn,
    compressNote,
    setCompressNote,
    selected,
    setSelected,
    kindFilter,
    setKindFilter,
    minSize,
    setMinSize,
    changedFilter,
    setChangedFilter,
    hasDates,
    run,
    scanVolume,
    chooseVolume,
    open,
    showInFinder,
    copyText,
    compressItem,
    askTrash,
    confirmItemTrash,
    moveItem,
    confirmItemMove,
    onRowKey,
    selectRow,
    activateRow,
    rescanBlocked,
    networkNotice,
    scanNotes,
    openFolder,
    crumbs,
    others,
    pickedPane,
    safeItems,
    freeable,
    groups,
    shown,
    notes,
    toggleGroup,
    internalActive,
    confirmMove,
    undoMove,
    installers,
    ejecting,
    ejectError,
    eject,
    kindOptions,
    sizeOptions,
    changedOptions,
    openFullDiskAccess,
    allRows,
    changed,
    filtersOn,
    rows,
    undated,
    largest,
    total,
    selectedRow,
    selectedInfo,
    onListKey,
    onViewKey,
    clearFilters,
    volumeList,
    localList,
    networkList,
    activeVolume,
    card,
    healthShown,
    toolAvailable,
    scanText,
    scopeText,
    changes,
    openFromChange,
    headline,
  };
}
