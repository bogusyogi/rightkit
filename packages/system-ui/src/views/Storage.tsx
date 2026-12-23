import { useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type MouseEvent as ReactMouseEvent } from "react";
import { systemHost } from "../host.js";
import { Badge, Button, ConfirmDialog, EmptyState, IconButton, Notice, Select, SegmentedControl, useContextMenu, Input, ProgressBar } from "@rightkit/react-shell/react";
import { Activity, ChevronDown, ChevronRight, Copy, File, Folder as FolderIcon, FolderInput, FolderOpen, HardDrive, Info, MoreHorizontal, Network, RefreshCw, ShieldCheck, Terminal, Trash2, Undo2, Usb, X } from "lucide-react";
import {
  api,
  ago,
  bytes,
  isStale,
  isWindows,
  reclaimableNote,
  signedBytes,
  tone,
  type CleanupFinding,
  type CleanupReport,
  type FileIdentity,
  type Folder,
  type InterruptedScan,
  type Growth,
  type HealthReport,
  type Inspect,
  type ChangedRange,
  type Row,
  type Volume,
} from "../api.js";
import { KINDS, kindOf, squarify, type KindId } from "../chart.js";
import { DriveHealthLine, DriveHealthPanel } from "./DriveHealth.js";
import { Duplicates } from "./Duplicates.js";
import { readKept, writeKept } from "../kept.js";
import { ChromeSnapshotsLine } from "./ChromeSnapshots.js";
import { upTo } from "./storageEstimate.js";
import { dateLocale, useSystemLabels, type SystemLabels } from "../labels.js";

import { clearVisibleInterval, visibleInterval } from "../visible.js";

const shortPath = (path: string) => path.replace(/^\/Users\/[^/]+/, "~");
const VISIBLE_GROUPS = 6;
const VISIBLE_NOTES = 3;

type Pane = "findings" | "folders" | "changes" | "duplicates";

interface Group {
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

const actionable = (r: Row) => !r.summary;

const mountFor = (root: string, list: Volume[]) =>
  list.find((v) => !v.internal && v.mount_point === root)?.mount_point ?? "/";

const onNetwork = (path: string, list: Volume[]) =>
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

const groupCount = (g: Group, t: SystemLabels) =>
  g.items.length === 1 ? "" : g.discovered ? t.storage.projects(g.items.length) : t.storage.items(g.items.length);

function noteIcon(f: CleanupFinding) {
  const text = `${f.action} ${f.reason}`.toLowerCase();
  if (text.includes("xcrun") || text.includes("terminal") || text.includes("command")) return Terminal;
  if (text.includes("in use") || text.includes("running")) return Activity;
  return Info;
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

const localTime = (secs: number) => new Date(secs * 1000).toLocaleString(dateLocale(), { dateStyle: "medium", timeStyle: "short" });

const SEARCH_LIMIT = 100;
const KEPT_SELECTED = "storage.selected";

export function Storage({ autoScan = true, scanOn = true, duplicatesOn = true }: { autoScan?: boolean; scanOn?: boolean; duplicatesOn?: boolean }) {
  const t = useSystemLabels();
  const TRASH = isWindows ? t.storage.recycleBin : t.storage.trash;
  const FILE_MANAGER = isWindows ? t.storage.fileExplorer : t.storage.finder;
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
  const itemMenu = useContextMenu<Row>(
    (row) => [
      { id: "finder", label: row.is_dir ? t.storage.openIn(FILE_MANAGER) : t.storage.revealIn(FILE_MANAGER), icon: <FolderOpen size={13} />, run: () => showInFinder(row.path) },
      { id: "copy-path", label: t.storage.copyPath, icon: <Copy size={13} />, shortcut: "mod+c", separatorBefore: true, run: () => copyText(row.path) },
      { id: "copy-name", label: t.storage.copyName, icon: <Copy size={13} />, run: () => copyText(row.name) },
      { id: "move", label: t.storage.moveToEllipsis, icon: <FolderInput size={13} />, separatorBefore: true, run: () => moveItem(row) },
      { id: "trash", label: t.storage.moveTo(TRASH), icon: <Trash2 size={13} />, shortcut: "mod+Backspace", danger: true, separatorBefore: true, run: () => askTrash(row) },
    ],
    t.storage.itemActions,
    { width: isWindows ? 280 : 200 },
  );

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
      parts.unshift({ name: path === folder.root ? folder.root_label : path.split("/").pop() || path, path });
      if (path === folder.root) break;
      path = path.slice(0, path.lastIndexOf("/")) || "/";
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
      await api.cleanupRestore(undo.id);
      setUndo(null);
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

  const segments = (
    <SegmentedControl
      label={t.storage.viewLabel}
      value={pane}
      options={[
        { value: "findings", label: t.storage.findings },
        { value: "folders", label: t.storage.folders },
        { value: "changes", label: t.storage.changes },
        { value: "duplicates", label: t.storage.duplicates },
      ]}
      onChange={(value) => {
        pickedPane.current = true;
        setPane(value as Pane);
      }}
    />
  );

  if (pane === "duplicates") {
    return (
      <div className="view st">
        <div className="st-bar">{segments}</div>
        <div className="st-scroll" tabIndex={0} aria-label={t.storage.duplicates}>
          {duplicatesOn ? <Duplicates /> : <EmptyState icon={<Copy size={22} />} title={t.storage.duplicatesOff} />}
        </div>
      </div>
    );
  }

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
  const ActiveIcon = activeVolume?.kind === "network" ? Network : activeVolume && !activeVolume.internal ? Usb : HardDrive;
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
  const headline = !report ? t.storage.headlineLooking : freeable > 0 ? t.storage.eligibleToMove(upTo(t, freeable)) : t.storage.nothingToClear;

  return (
    <div className="view st" onKeyDown={onViewKey}>
      <section className="st-volume" aria-label={t.storage.volume}>
        <div className="st-volume-line">
          <ActiveIcon size={15} strokeWidth={1.75} className="st-volume-icon" aria-hidden="true" />
          {volumeList.length > 0 ? (
            <Select
              className="st-select"
              label={t.storage.volume}
              value={active}
              disabled={busy}
              onChange={chooseVolume}
              options={[
                ...localList.map((v) => ({
                  value: v.mount_point,
                  label: v.internal ? `${v.name} · ${t.storage.startup}` : v.name,
                })),
                ...(networkList.length > 0
                  ? [{
                      label: t.storage.network,
                      options: networkList.map((v) => ({
                        value: v.mount_point,
                        disabled: v.state !== "ok",
                        label: v.state !== "ok"
                          ? `${v.name} · ${t.storage.notResponding}`
                          : v.available_bytes !== null
                            ? `${v.name} · ${t.storage.freeSpace(bytes(v.available_bytes))}`
                            : v.name,
                      })),
                    }]
                  : []),
              ]}
            />
          ) : (
            <span className="strong">{t.storage.noVolumes}</span>
          )}
          {activeVolume?.kind === "network" && <span className="st-net-label">{t.storage.network}</span>}
          {activeVolume && (
            <span className="st-free">
              {activeVolume.state !== "ok" ? (
                <span className="strong">{t.storage.notResponding}</span>
              ) : activeVolume.available_bytes !== null && activeVolume.total_bytes !== null ? (
                <>
                  <span className="strong">{t.storage.freeSpace(bytes(activeVolume.available_bytes))}</span>
                  <span className="muted">{t.storage.ofTotal(bytes(activeVolume.total_bytes))}</span>
                  {reclaimableNote(activeVolume, t.api) && <span className="muted">· {reclaimableNote(activeVolume, t.api)}</span>}
                </>
              ) : (
                <span className="muted">{t.storage.capacityUnknown}</span>
              )}
            </span>
          )}
          <Button size="sm" onClick={() => scanVolume(active)} disabled={busy || scanning || !scanOn || activeVolume?.state === "not responding"}>
            <RefreshCw size={12} />{" "}{t.storage.rescan}
          </Button>
        </div>
        {activeVolume && activeVolume.total_bytes !== null && activeVolume.available_bytes !== null && activeVolume.total_bytes > 0 && (
          <Bar label={t.storage.spaceUsed(activeVolume.name)} fraction={1 - activeVolume.available_bytes / activeVolume.total_bytes} height={6} />
        )}
        {(card || health) && (
          <div className="st-volume-foot">
            <DriveHealthLine card={card} toolAvailable={toolAvailable} />
            {card && (
              <Button variant="ghost" size="sm" onClick={() => setHealthOpen(healthShown ? null : active)} aria-expanded={healthShown}>
                {healthShown ? t.storage.hideDriveHealth : t.storage.driveHealth}
              </Button>
            )}
          </div>
        )}
      </section>

      <div className="st-meta">
        <span className="st-meta-text">{[scopeText, scanText].filter(Boolean).join(" · ")}</span>
        {installers.length > 0 && <span className="st-meta-text">{t.storage.mountedInstallers}</span>}
        {installers.map((v) => (
          <span className="st-chip" key={v.mount_point} title={v.mount_point}>
            <span className="st-chip-name">{v.name}</span>
            <span>{bytes(v.total_bytes ?? 0)}</span>
            <Button size="sm" variant="ghost" onClick={() => eject(v)} disabled={ejecting === v.mount_point}>
              {t.storage.eject}
            </Button>
          </span>
        ))}
        {ejectError && <span className="error">{ejectError}</span>}
      </div>

      <div className="st-bar">{segments}</div>

      {!scanOn && <Notice>{t.storage.scanOff}</Notice>}
      {interrupted && !scanning && (
        <Notice tone="warn">
          {t.storage.scanInterrupted(interrupted.root, localTime(interrupted.at), interrupted.footprint_mb, interrupted.cap_mb)}
        </Notice>
      )}
      {scanOn && activeVolume?.kind === "network" && !scanning && !folder && (
        <Notice
          action={activeVolume.state === "ok" ? (
            <Button size="sm" onClick={() => scanVolume(active)} disabled={busy}>
              {t.storage.scanAnyway}
            </Button>
          ) : undefined}
        >
          {activeVolume.state === "ok" ? t.storage.networkVolumeNotice : t.storage.networkNotAnswering}
        </Notice>
      )}
      {error && (
        <Notice tone="bad">
          <span className="ck-lines">{error}</span>
        </Notice>
      )}
      {compressNote && (
        <Notice
          action={(
            <Button size="sm" variant="ghost" onClick={() => setCompressNote(null)}>
              {t.storage.dismiss}
            </Button>
          )}
        >
          {compressNote}
        </Notice>
      )}
      {undo && (
        <Notice
          action={(
            <Button size="sm" variant="ghost" onClick={undoMove} disabled={busy}>
              <Undo2 size={12} />{" "}{t.storage.undo}
            </Button>
          )}
        >
          <span title={t.storage.estimate}>{undo.text}</span>
        </Notice>
      )}
      {folder?.needs_access && access !== null && access !== "granted" && !results && (
        <Notice
          tone="warn"
          action={(
            <Button size="sm" onClick={() => api.openFullDiskAccess()}>
              {isWindows ? t.storage.openFileSystemSettings : t.storage.openFullDiskAccess}
            </Button>
          )}
        >
          {isWindows ? t.storage.someFoldersWindows : t.storage.someFoldersMac}
        </Notice>
      )}
      {folder?.incomplete && !results && !(folder.needs_access && access !== null && access !== "granted") && (
        <div className="st-sub">
          {folder.unread
            ? t.storage.unreadCount(folder.unread.toLocaleString(), folder.unread === 1 ? t.storage.itemSingular : t.storage.itemPlural)
            : t.storage.someItemsUnread}{" "}
          {t.storage.limitsNote}
        </div>
      )}
      {folder && !folder.needs_access && folder.limited && !results && (
        <div className="st-sub">{t.storage.largeFolder}</div>
      )}

      <div className="st-scroll" tabIndex={0} aria-label={t.storage.storageContent}>
        {healthShown && (
          <DriveHealthPanel card={card} alerts={health?.alerts ?? []} toolAvailable={toolAvailable} />
        )}

        {pane === "findings" &&
          (internalActive ? (
            <section className="st-card" aria-label={t.storage.findings}>
              <div className="st-card-head">
                <div>
                  <h2 className="st-h" title={freeable > 0 ? t.storage.estimate : undefined}>
                    <ShieldCheck size={15} strokeWidth={1.75} aria-hidden="true" />
                    {headline}
                  </h2>
                  <p className="st-sub">
                    {t.storage.home}{report ? t.storage.scannedAgo(ago(report.scanned_at, t.api, dateLocale())) : ""}
                    {report && findingsBusy ? ` · ${t.storage.refreshing}` : ""}
                    {report && !findingsBusy && isStale(report.scanned_at) ? ` · ${t.storage.savedListStale}` : ""}
                  </p>
                </div>
                {safeItems.length > 1 && (
                  <Button size="sm" variant="primary" onClick={() => setPending({ label: t.storage.safeItems, items: safeItems })} disabled={busy}>
                    {t.storage.clearAllSafe(upTo(t, report?.safe_bytes ?? 0))}
                  </Button>
                )}
              </div>
              <ChromeSnapshotsLine info={report?.chrome_snapshots} />
              {shown.map((g) => {
                const expanded = openGroups.has(g.key);
                const count = groupCount(g, t);
                return (
                  <div key={g.key} className="st-finding">
                    <Button variant="ghost" className="st-disclose" onClick={() => toggleGroup(g.key)} aria-expanded={expanded}>
                      {expanded ? <ChevronDown size={14} aria-hidden="true" /> : <ChevronRight size={14} aria-hidden="true" />}
                      <span className="st-finding-text">
                        <span className="st-finding-title">
                          <span className="strong">
                            {g.label}
                            {count && <span className="muted"> · {count}</span>}
                          </span>
                          <Badge tone={g.risk === "safe" ? "ok" : "warn"}>{g.risk === "safe" ? t.storage.safe : t.storage.review}</Badge>
                        </span>
                        <span className="st-reason">{g.reason}</span>
                      </span>
                    </Button>
                    <span className="st-measure">
                      <span className="st-size" title={t.storage.estimate}>
                        {upTo(t, g.bytes, g.partial)}
                      </span>
                      <Button size="sm" onClick={() => setPending({ label: g.label, items: g.items })} disabled={busy}>
                        {t.storage.moveTo(TRASH)}
                      </Button>
                    </span>
                    {expanded && (
                      <div className="st-sub-items">
                        {g.items.map((f) => (
                          <div key={f.id} className="st-sub-item">
                            <span>
                              {g.items.length > 1 && <span>{f.name}</span>}
                              <span className="st-path" style={{ display: "block" }}>
                                {shortPath(f.path)}
                              </span>
                            </span>
                            <span className="st-size" title={t.storage.estimate}>
                              {upTo(t, f.bytes, f.partial)}
                            </span>
                            <Button size="sm" variant="ghost" onClick={() => setPending({ label: f.name, items: [f] })} disabled={busy}>
                              {t.storage.moveTo(TRASH)}
                            </Button>
                          </div>
                        ))}
                      </div>
                    )}
                  </div>
                );
              })}
              {groups.length > VISIBLE_GROUPS && (
                <Button variant="ghost" size="sm" className="st-more-btn" onClick={() => setShowAll(!showAll)}>
                  {showAll ? t.storage.showFewer : t.storage.showMore(groups.length - VISIBLE_GROUPS)}
                </Button>
              )}
              {others.length > 0 && (
                <div className="st-notes">
                  <div className="st-notes-head">{t.storage.notes}</div>
                  {notes.map((f) => {
                    const Icon = noteIcon(f);
                    return (
                      <div key={f.id} className="st-note" title={f.path}>
                        <Icon size={12} strokeWidth={1.75} aria-hidden="true" />
                        <span className="st-note-text">
                          {f.rule_name || f.name} · {f.reason}
                        </span>
                        <span className="st-note-size">{bytes(f.bytes)}</span>
                      </div>
                    );
                  })}
                  {others.length > VISIBLE_NOTES && (
                    <Button variant="ghost" size="sm" className="st-more-btn" onClick={() => setShowNotes(!showNotes)}>
                      {showNotes ? t.storage.showFewerNotes : t.storage.showMoreNotes(others.length - VISIBLE_NOTES)}
                    </Button>
                  )}
                </div>
              )}
            </section>
          ) : (
            <EmptyState
              icon={<ShieldCheck size={22} />}
              title={t.storage.findingsCover}
              action={
                <Button size="sm" onClick={() => setPane("folders")}>
                  {t.storage.browseThisDrive}
                </Button>
              }
            />
          ))}

        {pane === "folders" && (
          <section className="st-card" aria-label={t.storage.folders}>
            {results ? (
              <div className="st-sub">{t.storage.matches(results.length)}</div>
            ) : (
              <nav className="st-crumbs" aria-label={t.storage.folderPath}>
                {crumbs.map((c, i) => (
                  <span key={c.path}>
                    {i > 0 && <ChevronRight size={11} className="st-crumb-sep" aria-hidden="true" />}
                    <Button variant="ghost" size="sm" onClick={() => open(c.path)} disabled={busy} aria-current={i === crumbs.length - 1 ? "page" : undefined}>
                      {c.name}
                    </Button>
                  </span>
                ))}
              </nav>
            )}
            <Input
              className="search st-search"
              type="search"
              placeholder={t.storage.searchFiles}
              aria-label={t.storage.searchFiles}
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
            {isWindows && results !== null && searchSource === "windows_search" && (
              <p className="st-coverage">
                {t.storage.namesWindowsSearch}
              </p>
            )}
            {isWindows && results !== null && searchSource === "saved_scan" && (
              <p className="st-coverage">
                {changedFilter !== "any" ? t.storage.namesSavedChanged : t.storage.namesSavedNoAnswer}
              </p>
            )}
            <div className="st-filters" role="group" aria-label={t.storage.filters}>
              <Select className="st-select" label={t.storage.kind} value={kindFilter} onChange={setKindFilter} options={kindOptions} />
              <Select
                className="st-select"
                label={t.storage.size}
                value={String(minSize)}
                onChange={(v) => setMinSize(Number(v))}
                options={sizeOptions}
              />
              <Select
                className="st-select"
                label={t.storage.changed}
                value={changed}
                disabled={!hasDates}
                onChange={setChangedFilter}
                options={changedOptions}
              />
              {filtersOn && (
                <Button size="sm" variant="ghost" onClick={clearFilters}>
                  {t.storage.clearFilters}
                </Button>
              )}
              {allRows.length > 0 && (
                <span className="st-count" aria-live="polite">
                  {t.storage.shownCount(rows.length.toLocaleString(), allRows.length.toLocaleString())}
                  {undated > 0 && ` · ${t.storage.undatedCount(undated.toLocaleString(), undated === 1 ? t.storage.undatedOneItem : t.storage.undatedManyItems)}`}
                </span>
              )}
            </div>
            {!folder && (opening ? <div className="muted">{t.storage.loading}</div> : scanning && <div className="muted">{t.storage.scanning}</div>)}
            {folder && allRows.length === 0 && !busy && !scanning && (
              <EmptyState icon={<FolderIcon size={22} />} title={results ? t.storage.noMatches : t.storage.folderEmpty} />
            )}
            {allRows.length > 0 && rows.length === 0 && (
              <EmptyState
                icon={<FolderIcon size={22} />}
                title={t.storage.noItemsMatch}
                action={
                  <Button size="sm" onClick={clearFilters}>
                    {t.storage.clearFilters}
                  </Button>
                }
              />
            )}
            {rows.length > 0 && (
              <div className="st-split">
                <div className="st-split-main">
                {!results && <Treemap rows={rows} select={setSelected} open={open} finder={showInFinder} menu={itemMenu.open} />}
                <div className="st-list" onKeyDown={onListKey}>
                  {rows.map((r) => {
                    const id: KindId = kindOf(r.path, r.is_dir);
                    const kind = { ...KINDS[id], label: t.storageKinds[id] };
                    const pct = (r.bytes / total) * 100;
                    const isSelected = selected === r.path;
                    return (
                      <div
                        key={r.path}
                        data-path={r.path}
                        className={`st-row${actionable(r) ? " clickable" : ""}${isSelected ? " selected" : ""}`}
                        tabIndex={actionable(r) ? 0 : undefined}
                        aria-current={isSelected ? "true" : undefined}
                        onClick={() => {
                          if (actionable(r)) setSelected(r.path);
                        }}
                        onDoubleClick={() => {
                          if (!actionable(r)) return;
                          if (r.is_dir && !results) open(r.path);
                          else showInFinder(r.path);
                        }}
                        onKeyDown={(e) => onRowKey(e, r)}
                        onContextMenu={(e) => (actionable(r) ? itemMenu.open(e, r) : e.preventDefault())}
                        title={`${r.path}\n${kind.label}`}
                      >
                        <span className="st-name">
                          <i className="st-dot" style={{ background: kind.color }} />
                          {r.is_dir ? <FolderIcon size={13} aria-hidden="true" /> : <File size={13} aria-hidden="true" />}
                          <span>{results ? shortPath(r.path) : r.name}</span>
                        </span>
                        <Bar fraction={r.bytes / largest} color={kind.color} />
                        <span className="st-pct">{pct >= 1 ? `${Math.round(pct)}%` : "<1%"}</span>
                        <span className="st-size">{bytes(r.bytes)}</span>
                        {actionable(r) ? (
                          <IconButton
                            label={t.storage.actionsFor(r.name)}
                            aria-haspopup="menu"
                            onClick={(e) => {
                              e.stopPropagation();
                              itemMenu.open(e, r);
                            }}
                            onKeyDown={(e) => {
                              if (e.key !== "ArrowDown" && e.key !== "ArrowUp") e.stopPropagation();
                            }}
                            onDoubleClick={(e) => e.stopPropagation()}
                          >
                            <MoreHorizontal size={15} aria-hidden="true" />
                          </IconButton>
                        ) : (
                          <span />
                        )}
                      </div>
                    );
                  })}
                </div>
                </div>
                {selectedRow && (
                  <ItemInspector
                    row={selectedRow}
                    info={selectedInfo}
                    parentBytes={results ? null : total}
                    network={onNetwork(selectedRow.path, volumes)}
                    busy={busy}
                    onClose={() => setSelected(null)}
                    onOpen={open}
                    onReveal={showInFinder}
                    onCopy={copyText}
                    onMove={moveItem}
                    onTrash={askTrash}
                    onCompress={compressOn && /\.(jpe?g|png|mp4|m4v|mov)$/i.test(selectedRow.path) ? compressItem : undefined}
                  />
                )}
              </div>
            )}
          </section>
        )}

        {pane === "changes" &&
          (!internalActive ? (
            <EmptyState icon={<Info size={22} />} title={t.storage.changesTracked} />
          ) : changes.length === 0 ? (
            <EmptyState icon={<Info size={22} />} title={growth?.available ? t.storage.noChangesSinceScan : t.storage.noComparison}>
              {growth?.available ? null : (growth?.reason ?? t.storage.changesAppearAfterSecondScan)}
            </EmptyState>
          ) : (
            <section className="st-card" aria-label={t.storage.changes}>
              <div className="st-card-head">
                <div>
                  <h2 className="st-h">{t.storage.homeChanges}</h2>
                  <p className="st-sub">
                    {t.storage.sinceLastScan}
                    {growth?.since ? ` (${new Date(growth.since * 1000).toLocaleDateString(dateLocale(), { month: "short", day: "numeric" })})` : ""}
                  </p>
                </div>
              </div>
              <div className="st-changes">
                {changes.map((c) => (
                  <Button variant="ghost" key={c.path} className="st-change" onClick={() => openFromChange(c.path)} disabled={busy} title={c.path}>
                    <span>{shortPath(c.path)}</span>
                    <span className={`st-delta ${c.bytes > 0 ? "up" : "down"}`}>{signedBytes(c.bytes)}</span>
                  </Button>
                ))}
              </div>
            </section>
          ))}
      </div>

      {itemMenu.element}

      {pending && (
        <ConfirmDialog
          title={pending.items.length === 1 ? t.storage.moveNameToTrash(pending.items[0].name, TRASH) : t.storage.moveCountToTrash(pending.items.length, TRASH)}
          description={`${pending.items.length > 1 ? `${pending.label}: ` : ""}${t.storage.trashDescription(t.storage.items(pending.items.length), upTo(t, pending.items.reduce((s, f) => s + f.bytes, 0), pending.items.some((f) => f.partial)), TRASH, t.storage.estimate)} ${t.storage.trashFreesNothing(TRASH)}`}
          confirmLabel={t.storage.moveTo(TRASH)}
          onConfirm={confirmMove}
          onCancel={() => setPending(null)}
        />
      )}

      {itemTrash && (
        <ConfirmDialog
          title={t.storage.moveNameToTrash(itemTrash.row.name, TRASH)}
          description={`${t.storage.trashDescription(shortPath(itemTrash.row.path), upTo(t, itemTrash.row.bytes), TRASH, t.storage.estimate)} ${t.storage.trashFreesNothing(TRASH)}${onNetwork(itemTrash.row.path, volumes) ? t.storage.networkTrashNote : ""}`}
          confirmLabel={t.storage.moveTo(TRASH)}
          onConfirm={confirmItemTrash}
          onCancel={() => setItemTrash(null)}
        />
      )}

      {itemMove && (
        <ConfirmDialog
          title={t.storage.copyNameToDrive(itemMove.row.name)}
          description={`${t.storage.copiedAcrossDrives(shortPath(itemMove.destination), itemMove.row.name, shortPath(itemMove.target), TRASH)} ${t.storage.trashFreesNothing(TRASH)}`}
          confirmLabel={t.storage.copyAndMoveTo(TRASH)}
          onConfirm={confirmItemMove}
          onCancel={() => setItemMove(null)}
        />
      )}
    </div>
  );
}

const W = 600;
const H = 96;

function Treemap({
  rows,
  select,
  open,
  finder,
  menu,
}: {
  rows: Row[];
  select: (path: string) => void;
  open: (path: string) => void;
  finder: (path: string) => void;
  menu: (event: ReactMouseEvent | MouseEvent, row: Row) => void;
}) {
  const t = useSystemLabels();
  const items = rows.filter((r) => r.bytes > 0).slice(0, 40);
  if (items.length === 0) return null;
  const tiles = squarify(items.map((r) => r.bytes), W, H);
  return (
    <svg className="st-treemap" viewBox={`0 0 ${W} ${H}`} role="img" aria-label={t.storage.folderContents}>
      {items.map((r, i) => {
        const tile = tiles[i];
        const id: KindId = kindOf(r.path, r.is_dir);
        const kind = { ...KINDS[id], label: t.storageKinds[id] };
        const chars = Math.floor((tile.w - 8) / 6.4);
        return (
          <g
            key={r.path}
            onClick={() => {
              if (actionable(r)) select(r.path);
            }}
            onDoubleClick={() => {
              if (!actionable(r)) return;
              if (r.is_dir) open(r.path);
              else finder(r.path);
            }}
            onContextMenu={(e) => (actionable(r) ? menu(e, r) : e.preventDefault())}
            style={{ cursor: actionable(r) ? "pointer" : "default" }}
          >
            <title>{`${r.name}: ${bytes(r.bytes)}`}</title>
            <rect x={tile.x + 0.5} y={tile.y + 0.5} width={Math.max(tile.w - 1, 0)} height={Math.max(tile.h - 1, 0)} rx={2} fill={kind.color} opacity={0.88} />
            {tile.w > 46 && tile.h > 16 && chars > 3 && (
              <text x={tile.x + 4} y={tile.y + 13} fontSize={11} fill="#fff" style={{ pointerEvents: "none" }}>
                {r.name.length > chars ? r.name.slice(0, chars - 1) + "…" : r.name}
              </text>
            )}
          </g>
        );
      })}
    </svg>
  );
}

const PREVIEW_TYPES: Record<string, string> = { png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp" };
const previewType = (path: string) => PREVIEW_TYPES[/\.([^./\\]+)$/.exec(path)?.[1]?.toLowerCase() ?? ""];

function ItemPreview({ row, network }: { row: Row; network: boolean }) {
  const t = useSystemLabels();
  const type =row.is_dir || network ? undefined : previewType(row.path);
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
  if (row.is_dir) return null;
  if (network && previewType(row.path)) return <div className="st-sub">{t.storage.noPreviewNetwork}</div>;
  if (!type) return null;
  const current = loaded?.path === row.path ? loaded : null;
  if (!current) return <div className="st-sub">{t.storage.readingPreview}</div>;
  if (current.url) return <img className="st-preview-image" src={current.url} alt={t.storage.previewOf(row.name)} />;
  return <div className="st-sub">{current.reason}</div>;
}

function ItemInspector({
  row,
  info,
  parentBytes,
  network,
  busy,
  onClose,
  onOpen,
  onReveal,
  onCopy,
  onMove,
  onTrash,
  onCompress,
}: {
  row: Row;
  info: { data: Inspect | null; error: string | null } | null;
  parentBytes: number | null;
  network: boolean;
  busy: boolean;
  onClose: () => void;
  onOpen: (path: string) => void;
  onReveal: (path: string) => void;
  onCopy: (text: string) => void;
  onMove: (row: Row) => void;
  onTrash: (row: Row) => void;
  onCompress?: (row: Row) => void;
}) {
  const t = useSystemLabels();
  const TRASH = isWindows ? t.storage.recycleBin : t.storage.trash;
  const FILE_MANAGER = isWindows ? t.storage.fileExplorer : t.storage.finder;
  const id: KindId = kindOf(row.path, row.is_dir);
  const kind = { ...KINDS[id], label: t.storageKinds[id] };
  const data = info?.data ?? null;
  const field = (pick: (d: Inspect) => string) => (!info ? t.storage.reading : data ? pick(data) : t.storage.unknown);
  const logical = data?.logical_bytes ?? null;
  const difference = logical === null ? null : row.bytes - logical;
  const share = parentBytes ? (row.bytes / parentBytes) * 100 : null;
  return (
    <aside className="st-inspector" aria-label={t.storage.itemDetails}>
      <div className="st-inspector-head">
        <span className="st-inspector-title">
          {row.is_dir ? <FolderIcon size={14} aria-hidden="true" /> : <File size={14} aria-hidden="true" />}
          <span>{row.name}</span>
        </span>
        <Button size="sm" variant="ghost" onClick={onClose}>
          <X size={12} aria-hidden="true" />{" "}{t.storage.close}
        </Button>
      </div>
      <div className="st-inspector-path-line">
        <span className="st-inspector-path">{row.path}</span>
        <Button size="sm" onClick={() => onCopy(row.path)}>
          <Copy size={12} aria-hidden="true" />{" "}{t.storage.copyPath}
        </Button>
      </div>
      <ItemPreview row={row} network={network} />
      <dl className="st-facts">
        <dt>{t.storage.kind}</dt>
        <dd>{kind.label}</dd>
        <dt>{t.storage.logicalSize}</dt>
        <dd>{row.is_dir ? (info ? t.storage.unknown : t.storage.reading) : field((d) => (d.logical_bytes == null ? t.storage.unknown : bytes(d.logical_bytes)))}</dd>
        <dt>{t.storage.allocatedSize}</dt>
        <dd>{bytes(row.bytes)}</dd>
        {difference !== null && Math.abs(difference) >= 1_000_000 && (
          <>
            <dt>{t.storage.allocatedMinusLogical}</dt>
            <dd>{signedBytes(difference)}</dd>
          </>
        )}
        {share !== null && (
          <>
            <dt>{t.storage.shareOfFolder}</dt>
            <dd>{share >= 1 ? `${Math.round(share)}%` : "<1%"}</dd>
          </>
        )}
        {row.is_dir && (
          <>
            <dt>{t.storage.filesDirectlyInside}</dt>
            <dd>{field((d) => (d.files == null ? t.storage.unknown : d.files.toLocaleString()))}</dd>
            <dt>{t.storage.foldersDirectlyInside}</dt>
            <dd>{field((d) => (d.folders == null ? t.storage.unknown : d.folders.toLocaleString()))}</dd>
          </>
        )}
        <dt>{t.storage.created}</dt>
        <dd>{field((d) => (d.created_at == null ? t.storage.unknown : localTime(d.created_at)))}</dd>
        <dt>{t.storage.modified}</dt>
        <dd>
          {info || !row.modified
            ? field((d) => (d.modified_at == null ? t.storage.unknown : localTime(d.modified_at)))
            : `${localTime(row.modified)}${row.is_dir ? t.storage.newestInside : ""}`}
        </dd>
      </dl>
      {info?.error && <div className="st-sub">{info.error}</div>}
      <div className="st-inspector-actions">
        {row.is_dir && (
          <Button size="sm" onClick={() => onOpen(row.path)} disabled={busy}>
            <FolderOpen size={12} aria-hidden="true" />{" "}{t.storage.openFolder}
          </Button>
        )}
        <Button size="sm" onClick={() => onReveal(row.path)}>
          {row.is_dir ? t.storage.openIn(FILE_MANAGER) : t.storage.revealIn(FILE_MANAGER)}
        </Button>
        <Button size="sm" onClick={() => onMove(row)} disabled={busy}>
          <FolderInput size={12} aria-hidden="true" />{" "}{t.storage.moveToEllipsis}
        </Button>
        {onCompress && (
          <Button size="sm" onClick={() => onCompress(row)} disabled={busy} title={t.storage.compressTitle}>
            {t.storage.compressCopy}
          </Button>
        )}
        <Button size="sm" variant="ghost" onClick={() => onTrash(row)} disabled={busy}>
          <Trash2 size={12} aria-hidden="true" />{" "}{t.storage.moveTo(TRASH)}
        </Button>
      </div>
      <p className="st-help">{t.storage.helpText(TRASH)}</p>
    </aside>
  );
}

export function Bar({ label, fraction, height = 4, color }: { label?: string; fraction: number; height?: number; color?: string }) {
  const f = Math.min(Math.max(fraction, 0), 1);
  return (
    <div className="bar" style={{ height, color: color ?? tone(f) }}
      role={label ? "meter" : undefined} aria-label={label} aria-hidden={label ? undefined : true}
      aria-valuemin={label ? 0 : undefined} aria-valuemax={label ? 100 : undefined}
      aria-valuenow={label ? Math.round(f * 100) : undefined}>
      <div className="usage-fill" aria-hidden="true">
        <ProgressBar value={f * 100} label={label ?? ""} />
      </div>
    </div>
  );
}
