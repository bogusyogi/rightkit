// Sidebar label visibility, forwarding addresses, the vacation responder and Gmail filters.
import { useEffect } from "react";
import { useAppStore } from "../store/index.js";
import { createFilterFull, deleteFilter, listFilters, replaceFilter, updateVacation } from "../lib/ipc.js";
import { userLabelsOf } from "../lib/mail.js";
import { mailLabels } from "../lib/host.js";
import type { FilterBuilder } from "../store/types.js";

export function useLabelVisibility() {
  const labels = useAppStore((s) => s.labels);
  const hiddenLabels = useAppStore((s) => s.hiddenLabels);
  const toggleLabelHidden = useAppStore((s) => s.toggleLabelHidden);
  return userLabelsOf(labels).map((l) => ({
    id: l.id,
    name: l.name,
    shown: !hiddenLabels.has(l.id),
    toggle: () => toggleLabelHidden(l.id),
  }));
}

/** The account's verified forwarding addresses (read only), or null with no account. */
export function useForwardingSettings() {
  const activeAccount = useAppStore((s) => s.activeAccount);
  const forwarding = useAppStore((s) => s.forwarding);
  return activeAccount ? { addresses: forwarding } : null;
}

// Vacation dates are calendar days: a picked day is local midnight, shown in local time.
function isoDay(ms: string | null | undefined): string {
  if (!ms) return "";
  const d = new Date(Number(ms));
  const pad = (n: number) => String(n).padStart(2, "0");
  // Four-digit year, zero-padded: a partly typed year (e.g. 0202) must stay a valid date value.
  const year = String(d.getFullYear()).padStart(4, "0");
  return `${year}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

// The end day is the last day of the reply. Gmail answers only mail received before `endTime`, so
// that is the start of the following day.
function localDayMs(day: string, daysAfter = 0): string {
  const [y, m, d] = day.split("-").map(Number);
  // The Date(y, m, d) constructor maps years 0-99 to 1900-1999, so set the year explicitly.
  const date = new Date(0);
  date.setFullYear(y, m - 1, d + daysAfter);
  date.setHours(0, 0, 0, 0);
  return String(date.getTime());
}

/** Null until there is an account and its responder has loaded. */
export function useVacationSettings() {
  const activeAccount = useAppStore((s) => s.activeAccount);
  const vacation = useAppStore((s) => s.vacation);
  const vacationSaving = useAppStore((s) => s.vacationSaving);
  const setVacation = useAppStore((s) => s.setVacation);
  const setVacationSaving = useAppStore((s) => s.setVacationSaving);
  const setErr = useAppStore((s) => s.setErr);
  const showUndo = useAppStore((s) => s.showUndo);

  if (!activeAccount || !vacation) return null;
  const account = activeAccount;
  const current = vacation;

  function save() {
    if (vacationSaving) return;
    // Validate before touching the live Gmail auto-reply.
    if (current.enableAutoReply) {
      if (!current.responseSubject.trim() && !current.responseBodyPlainText.trim()) {
        setErr(mailLabels().vacationNeedsText);
        return;
      }
      const start = current.startTime ? Number(current.startTime) : null;
      const end = current.endTime ? Number(current.endTime) : null;
      if (start != null && end != null && start >= end) {
        setErr(mailLabels().vacationDatesReversed);
        return;
      }
    }
    setErr(null);
    setVacationSaving(true);
    updateVacation(account, current)
      .then(() => showUndo(mailLabels().vacationSaved, [], ""))
      .catch((e) => setErr(String(e)))
      .finally(() => setVacationSaving(false));
  }

  const startDay = isoDay(current.startTime);
  const endDay = isoDay(current.endTime && String(Number(current.endTime) - 1));

  return {
    account,
    value: current,
    /** Edit fields; nothing is sent until save. */
    set: (patch: Partial<typeof current>) => setVacation({ ...current, ...patch }),
    /** Values for date inputs, "" when unset. */
    startDay,
    endDay,
    /** The latest start the end date allows; undefined when no end is set. */
    startMax: endDay || undefined,
    /** The earliest end the start date allows; undefined when no start is set. */
    endMin: startDay || undefined,
    setStartDay: (day: string) => setVacation({ ...current, startTime: day ? localDayMs(day) : null }),
    setEndDay: (day: string) => setVacation({ ...current, endTime: day ? localDayMs(day, 1) : null }),
    saving: vacationSaving,
    save,
  };
}

export type FilterAction = { kind: "trash" } | { kind: "skip-inbox" } | { kind: "label"; name: string };

/** The filter builder and the account's filters, or null with no account. */
export function useFilterSettings({ onEditStart }: {
  /** Runs when the form is filled to edit a filter, so the host can bring it into view. */
  onEditStart?: () => void;
} = {}) {
  const activeAccount = useAppStore((s) => s.activeAccount);
  const fb = useAppStore((s) => s.fb);
  const setFb = useAppStore((s) => s.setFb);
  const filters = useAppStore((s) => s.filters);
  const setFilters = useAppStore((s) => s.setFilters);
  const labels = useAppStore((s) => s.labels);
  const setErr = useAppStore((s) => s.setErr);
  const showUndo = useAppStore((s) => s.showUndo);
  const startedId = activeAccount && fb.editing?.account === activeAccount ? fb.editing.id : null;
  useEffect(() => {
    if (startedId) onEditStart?.();
  }, [startedId]); // eslint-disable-line react-hooks/exhaustive-deps

  if (!activeAccount) return null;
  const account = activeAccount;
  const labelNameOf = (id: string) => labels.find((l) => l.id === id)?.name ?? id;

  const emptyForm: FilterBuilder = {
    from: "",
    to: "",
    subject: "",
    query: "",
    hasAttachment: false,
    skipInbox: false,
    markRead: false,
    star: false,
    trash: false,
    labelId: "",
  };
  // An edit belongs to the account it was started on.
  const editing = fb.editing?.account === account ? fb.editing : undefined;
  const reload = () => listFilters(account).then(setFilters).catch((e) => setErr(String(e)));

  function edit(f: (typeof filters)[number]) {
    const labelId = userLabelsOf(labels).find((l) => f.add_labels.includes(l.id))?.id ?? "";
    setFb({
      from: f.from,
      to: f.to,
      subject: f.subject,
      query: f.query,
      hasAttachment: f.has_attachment,
      skipInbox: f.remove_labels.includes("INBOX"),
      markRead: f.remove_labels.includes("UNREAD"),
      star: f.add_labels.includes("STARRED"),
      trash: f.add_labels.includes("TRASH"),
      labelId,
      editing: {
        account,
        id: f.id,
        // Actions the form has no control for are kept as they are.
        keepAdd: f.add_labels.filter((l) => l !== "STARRED" && l !== "TRASH" && l !== labelId),
        keepRemove: f.remove_labels.filter((l) => l !== "INBOX" && l !== "UNREAD"),
      },
    });
  }

  async function create() {
    // A filter being edited may match on a field the form does not show; the core checks it.
    if (!editing && !fb.from.trim() && !fb.to.trim() && !fb.subject.trim() && !fb.query.trim() && !fb.hasAttachment) {
      setErr(mailLabels().filterNeedsCriterion);
      return;
    }
    const add: string[] = [];
    const remove: string[] = [];
    if (fb.skipInbox) remove.push("INBOX");
    if (fb.markRead) remove.push("UNREAD");
    if (fb.star) add.push("STARRED");
    if (fb.trash) add.push("TRASH");
    if (fb.labelId) add.push(fb.labelId);
    const fields = [fb.from.trim(), fb.to.trim(), fb.subject.trim(), fb.query.trim(), fb.hasAttachment] as const;
    try {
      if (editing) {
        await replaceFilter(account, editing.id, ...fields, [...add, ...editing.keepAdd], [...remove, ...editing.keepRemove]);
      } else {
        await createFilterFull(account, ...fields, add, remove);
      }
      setFb(emptyForm);
      reload();
      showUndo(editing ? mailLabels().filterSaved : mailLabels().filterCreated, [], "");
    } catch (e) {
      setErr(String(e));
      // A half-finished change leaves both filters; show what Gmail holds now.
      if (editing) reload();
    }
  }

  return {
    form: {
      value: fb,
      set: (patch: Partial<FilterBuilder>) => setFb({ ...fb, ...patch }),
      labels: userLabelsOf(labels).map((l) => ({ id: l.id, name: l.name })),
      create,
      /** The id of the filter being edited, when `create` will change it instead. */
      editingId: editing?.id ?? null,
      cancelEdit: () => setFb(emptyForm),
    },
    rows: filters.map((f) => {
      const criterion: { field: "from" | "to" | "subject" | "any"; value: string } = f.from
        ? { field: "from", value: f.from }
        : f.to
          ? { field: "to", value: f.to }
          : f.subject
            ? { field: "subject", value: f.subject }
            : { field: "any", value: "" };
      const trashes = f.add_labels.includes("TRASH");
      const actions: FilterAction[] = [
        ...(trashes ? [{ kind: "trash" as const }] : []),
        ...(f.remove_labels.includes("INBOX") && !trashes ? [{ kind: "skip-inbox" as const }] : []),
        ...f.add_labels.filter((l) => l !== "TRASH").map((l) => ({ kind: "label" as const, name: labelNameOf(l) })),
      ];
      return {
        id: f.id,
        criterion,
        actions,
        edit: () => edit(f),
        remove: () =>
          deleteFilter(account, f.id)
            .then(() => setFilters((prev) => prev.filter((x) => x.id !== f.id)))
            .catch((e) => setErr(String(e))),
      };
    }),
  };
}
