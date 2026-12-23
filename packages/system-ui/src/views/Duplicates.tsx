import { createDuplicateReview, useDuplicateReview } from "../duplicateReview.js";
import { Badge, Button, ConfirmDialog, EmptyState, Input, Notice } from "@rightkit/react-shell/react";
import { Copy } from "lucide-react";
import { bytes, isWindows } from "../api.js";
import { systemHost } from "../host.js";
import { useSystemLabels } from "../labels.js";

const shortPath = (path: string) => path.replace(/^\/Users\/[^/]+/, "~");

const reviews = new WeakMap<object, ReturnType<typeof createDuplicateReview>>();

/** One review per host client, so results and pending moves survive view unmounts. */
function hostReview() {
  const client = systemHost().client;
  let review = reviews.get(client);
  if (!review) reviews.set(client, (review = createDuplicateReview(client)));
  return review;
}

export function Duplicates() {
  const t = useSystemLabels();
  const { folder, draft, setDraft, report, busy, error: failure, result, pending, setPending, find,
    moveToTrash, groups, reclaimable, itemsFor, chooseHome } = useDuplicateReview(hostReview());
  const trash = isWindows ? t.duplicates.recycleBin : t.duplicates.trash;
  const notice = result == null ? null :
    t.duplicates.moved(t.duplicates.copies(result.moved.length), trash, bytes(result.moved_bytes)) +
    (result.skipped.length ? t.duplicates.skipped(result.skipped.length) : "");
  const error = failure ?? (result?.skipped.length ? result.skipped.map((s) => `${shortPath(s.path)}: ${s.reason}`).join("\n") : null);

  return (
    <div className="duplicates">
      <div className="toolbar dup-controls">
        <Input
          className="search dup-path"
          aria-label={t.duplicates.folderLabel}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") find();
          }}
          placeholder={t.duplicates.placeholder}
        />
        <Button size="sm" variant="ghost" onClick={chooseHome} disabled={busy}>
          {t.duplicates.home}
        </Button>
        <Button size="sm" onClick={find} disabled={busy || !draft.trim()}>
          <Copy size={12} /> {busy ? t.duplicates.looking : t.duplicates.findCopies}
        </Button>
      </div>

      {busy && <div className="muted small">{t.duplicates.reading(shortPath(draft.trim()))}</div>}
      {notice && <Notice className="small">{notice}</Notice>}
      {error && <div className="error" style={{ whiteSpace: "pre-wrap" }}>{error}</div>}

      {report && !busy && (
        <>
          <div className="muted small">
            {groups.length === 0
              ? t.duplicates.noExtraCopies(shortPath(folder))
              : t.duplicates.groupsSummary(
                t.duplicates.copies(groups.reduce((n, g) => n + g.extras.length, 0)),
                groups.length,
                groups.length === 1 ? t.duplicates.group : t.duplicates.groups,
                bytes(reclaimable),
                trash,
              )}
            {t.duplicates.checked(report.files_considered.toLocaleString())}
            {report.truncated ? t.duplicates.truncated : ""}
            {report.skipped.length ? t.duplicates.skippedLinks(report.skipped.length) : ""}
          </div>
          {report.diagnostics.map((line) => (
            <div key={line} className="muted small">{line}</div>
          ))}
        </>
      )}

      {!report && !busy && !error && <EmptyState icon={<Copy size={22} />} title={t.duplicates.chooseFolder} />}

      {groups.map((group) => {
        const all = itemsFor(group.kept_path, group.size_bytes, group.extras);
        return (
          <section className="card-block dup-group" key={group.kept_path}>
            <div className="block-head">
              <span className="strong">
                {t.duplicates.copies(group.extras.length + 1)} · {bytes(group.size_bytes)} {t.duplicates.each}
              </span>
              <Button size="sm" onClick={() => setPending({ title: t.duplicates.copiesOf(t.duplicates.copies(all.length), shortPath(group.kept_path)), items: all })} disabled={busy}>
                {t.duplicates.moveExtras(all.length, all.length === 1 ? t.duplicates.extra : t.duplicates.extras, trash)}
              </Button>
            </div>
            <div className="dup-row">
              <Badge tone="ok">{t.duplicates.keep}</Badge>
              <span className="name small" title={group.kept_path}>{shortPath(group.kept_path)}</span>
              <span />
              <span />
            </div>
            {group.extras.map((path) => (
              <div className="dup-row sub" key={path}>
                <span />
                <span className="name small" title={path}>{shortPath(path)}</span>
                <span className="size small">{bytes(group.size_bytes)}</span>
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => setPending({ title: shortPath(path), items: itemsFor(group.kept_path, group.size_bytes, [path]) })}
                  disabled={busy}
                >
                  {t.duplicates.moveTo(trash)}
                </Button>
              </div>
            ))}
          </section>
        );
      })}

      {pending && (
        <ConfirmDialog
          title={pending.items.length === 1 ? t.duplicates.moveThisCopy(trash) : t.duplicates.moveCopies(pending.items.length, trash)}
          description={t.duplicates.pendingDescription(
            pending.title,
            t.duplicates.copies(pending.items.length),
            bytes(pending.items.reduce((s, i) => s + i.bytes, 0)),
            trash,
          )}
          confirmLabel={t.duplicates.moveTo(trash)}
          onConfirm={() => moveToTrash(pending.items)}
          onCancel={() => setPending(null)}
        />
      )}
    </div>
  );
}
