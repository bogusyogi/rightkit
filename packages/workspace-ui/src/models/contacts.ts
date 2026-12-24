// Contacts behaviour: the list, search and directory lookup, the editor, import, export and merging duplicates;
// and the sidebar's contact groups.
import { useEffect, useMemo, useRef, useState } from "react";
import type { ContactFull, Recipient } from "../client.js";
import { useWorkspaceClient, useWorkspaceHost, useWorkspaceLook, useWorkspaceState } from "../host.js";
import { avatarColor, initialOf } from "../lib/avatar.js";
import { buildVcf, parseVcf, parseContactsCsv, type VCardContact } from "../lib/vcard.js";
import { EMPTY_EDITOR, type Editor } from "../lib/contactEditor.js";
import { createLatest, latestFor } from "../lib/latest.js";
import { useWorkspaceLabels, type WorkspaceModelOptions } from "./labels.js";

export interface ContactsModelOptions extends WorkspaceModelOptions {
  /** Avatar colours; overrides the host's `look.avatarPalette`. With neither, rows carry no colour. */
  avatarPalette?: readonly string[];
}

/** File types `importFile` reads. */
export const CONTACT_IMPORT_ACCEPT = ".vcf,.csv";

const NO_CONTACTS: ContactFull[] = [];
const NO_RESULTS: Recipient[] = [];

/** The contact list. Call it once per list; it loads on mount and on account change. */
export function useContactsModel(o: ContactsModelOptions = {}) {
  const labels = useWorkspaceLabels(o.labels);
  const look = useWorkspaceLook();
  const palette = o.avatarPalette ?? look?.avatarPalette;
  const colorOf = (key: string) => (palette ? avatarColor(key, palette) : undefined);
  const { searchRecipients, listAllContacts, createContact, updateContact, mergeContacts, deleteContact, saveTextDownload } = useWorkspaceClient();
  const showDialog = useWorkspaceHost().dialog;
  const openComposeTo = useWorkspaceHost().composeTo;
  const activeAccount = useWorkspaceState((s) => s.activeAccount);
  const setErr = useWorkspaceHost().reportError;
  const showUndo = useWorkspaceHost().notify;
  const contactsQuery = useWorkspaceState((s) => s.contactsQuery);
  const setContactsQuery = useWorkspaceState((s) => s.setContactsQuery);
  const contactsBusy = useWorkspaceState((s) => s.contactsBusy);
  const setContactsBusy = useWorkspaceState((s) => s.setContactsBusy);
  const contactDupes = useWorkspaceState((s) => s.contactDupes);
  const setContactDupes = useWorkspaceState((s) => s.setContactDupes);
  // Both lists carry the account they were read for, so a switch never shows one account's people under another.
  const [loaded, setLoaded] = useState<{ account: string; list: ContactFull[] } | null>(null);
  const [found, setFound] = useState<{ account: string; list: Recipient[] } | null>(null);
  const contacts = loaded && loaded.account === activeAccount ? loaded.list : NO_CONTACTS;
  const dirResults = found && found.account === activeAccount ? found.list : NO_RESULTS;
  const [editor, setEditor] = useState<Editor | null>(null);
  const searchTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const [own] = useState(() => ({ list: createLatest(), search: createLatest(), editor: createLatest() }));
  const store = useWorkspaceHost().useState;
  const busyLoads = latestFor(store, "contactsBusy");
  const dupeAccounts = latestFor(store, "contactDupes");
  function load(account: string) {
    const isLatest = own.list.take();
    const ownsBusy = busyLoads.take();
    setContactsBusy(true);
    own.list
      .wait(listAllContacts(account))
      .then((cs) => {
        if (!isLatest()) return;
        setLoaded({
          account,
          list: cs.sort((a, b) => (a.display_name || a.emails[0] || "").localeCompare(b.display_name || b.emails[0] || "")),
        });
      })
      .catch((e) => {
        if (isLatest()) setErr(String(e));
      })
      .finally(() => {
        if (ownsBusy()) setContactsBusy(false);
      });
  }
  /** After a change: the account on screen now, which may no longer be this render's. */
  function reloadAfterChange() {
    void own.list.again?.();
  }
  /** Marks the list busy; the returned call clears it unless a later load or change has taken over. */
  function startBusy() {
    const ownsBusy = busyLoads.take();
    setContactsBusy(true);
    return () => {
      if (ownsBusy()) setContactsBusy(false);
    };
  }
  useEffect(() => {
    if (dupeAccounts.switched(activeAccount)) {
      setContactDupes(null);
      setEditor(null);
      own.editor.take();
    }
    own.search.take();
    if (activeAccount) {
      own.list.again = () => load(activeAccount);
      void own.list.again();
    } else {
      own.list.take();
      own.list.again = undefined;
      busyLoads.take();
      setContactsBusy(false);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- load is a plain function redefined every render (closes over setErr/setContactsBusy); tracking it would refetch the full contact list on every render instead of only on account change.
  }, [activeAccount]);
  // Local filter is instant; the directory lookup (≥2 chars) is debounced so we
  // don't fire an IPC call on every keystroke.
  function search(q: string) {
    setContactsQuery(q);
    clearTimeout(searchTimer.current);
    const isLatest = own.search.take();
    if (!activeAccount || q.trim().length < 2) {
      setFound(null);
      return;
    }
    searchTimer.current = setTimeout(() => {
      searchRecipients(activeAccount, q.trim())
        .then((rs) => {
          if (isLatest()) setFound({ account: activeAccount, list: rs });
        })
        .catch(() => {
          if (isLatest()) setFound(null);
        });
    }, 280);
  }
  const query = contactsQuery.trim().toLowerCase();
  const filtered = useMemo(() => {
    if (!query) return contacts;
    return contacts.filter(
      (c) =>
        c.display_name.toLowerCase().includes(query) ||
        c.emails.some((e) => e.toLowerCase().includes(query)) ||
        c.org.toLowerCase().includes(query)
    );
  }, [contacts, query]);
  // Directory hits not already in the personal list (only while searching).
  const extraDir = useMemo(() => {
    if (query.length < 2) return [];
    const known = new Set(contacts.flatMap((c) => c.emails.map((e) => e.toLowerCase())));
    return dirResults.filter((r) => r.email && !known.has(r.email.toLowerCase()));
  }, [dirResults, contacts, query]);
  function emailContact(addr: string) {
    openComposeTo(addr, "", "");
  }
  function startCreate() {
    setEditor(EMPTY_EDITOR);
  }
  function startEdit(c: ContactFull) {
    setEditor({
      resource_name: c.resource_name,
      etag: c.etag,
      name: c.display_name,
      emails: c.emails.length ? c.emails : [""],
      phones: c.phones.length ? c.phones : [""],
    });
  }
  function saveEditor() {
    if (!activeAccount || !editor) return;
    const name = editor.name.trim();
    // An emptied line stays in an update: its place tells which label belongs to which value.
    const lines = (values: string[]) => values.map((v) => v.trim()).filter((v) => v || editor.resource_name);
    const emails = lines(editor.emails);
    const phones = lines(editor.phones);
    if (!name && !emails.some(Boolean)) {
      setErr(labels.contactNeedsNameOrEmail);
      return;
    }
    const done = startBusy();
    const sameAccount = own.editor.current();
    const op = editor.resource_name
      ? updateContact(activeAccount, editor.resource_name, editor.etag, name, emails, phones)
      : createContact(activeAccount, name, emails, phones);
    op.then(() => {
      showUndo(editor.resource_name ? labels.contactSaved : labels.contactCreated);
      // After an account switch the editor on screen is another one.
      if (sameAccount()) setEditor(null);
      reloadAfterChange();
    })
      .catch((e) => setErr(String(e)))
      .finally(done);
  }
  async function removeContact(c: ContactFull) {
    if (!activeAccount) return;
    if ((await showDialog({ kind: "confirm", message: labels.contactConfirmDelete(c.display_name || c.emails[0] || labels.contactNoName) })) !== "ok")
      return;
    const done = startBusy();
    deleteContact(activeAccount, c.resource_name)
      .then(() => {
        showUndo(labels.contactDeleted);
        setLoaded((prev) => prev && { ...prev, list: prev.list.filter((x) => x.resource_name !== c.resource_name) });
        // The server already has the change, so a superseded load repeats at once.
        own.list.edit()();
      })
      .catch((e) => setErr(String(e)))
      .finally(done);
  }
  function exportContacts() {
    if (!activeAccount || contactsBusy) return;
    const vcf = buildVcf(
      contacts.map((c) => ({ name: c.display_name, emails: c.emails, phones: c.phones, org: c.org }))
    );
    // Saved natively to Downloads (exclusive atomic publish), like every other download.
    saveTextDownload("contacts.vcf", vcf)
      .then(() => showUndo(labels.contactExported(contacts.length)))
      .catch((e) => setErr(String(e)));
  }
  function importFile(file: File) {
    if (!activeAccount) return;
    let done: (() => void) | undefined;
    file
      .text()
      .then(async (text) => {
        const parsed: VCardContact[] = file.name.toLowerCase().endsWith(".csv")
          ? parseContactsCsv(text)
          : parseVcf(text);
        if (parsed.length === 0) {
          setErr(labels.contactNoneInFile);
          return;
        }
        if ((await showDialog({ kind: "confirm", message: labels.contactConfirmImport(parsed.length, activeAccount) })) !== "ok") return;
        done = startBusy();
        let ok = 0;
        for (const c of parsed) {
          try {
            await createContact(activeAccount, c.name, c.emails, c.phones);
            ok++;
          } catch (e) {
            setErr(String(e));
            break;
          }
        }
        showUndo(labels.contactImported(ok, parsed.length));
        reloadAfterChange();
      })
      .catch((e) => setErr(String(e)))
      .finally(() => done?.());
  }
  function findDuplicates() {
    if (!activeAccount || contactsBusy) return;
    const byEmail = new Map<string, ContactFull[]>();
    for (const c of contacts) {
      for (const e of c.emails) {
        const key = e.trim().toLowerCase();
        if (!key) continue;
        const arr = byEmail.get(key) ?? [];
        if (!arr.includes(c)) arr.push(c);
        byEmail.set(key, arr);
      }
    }
    const seen = new Set<string>();
    const groups: { primary: ContactFull; dups: ContactFull[] }[] = [];
    for (const arr of byEmail.values()) {
      if (arr.length < 2) continue;
      const key = arr.map((c) => c.resource_name).sort().join("|");
      if (seen.has(key)) continue;
      seen.add(key);
      groups.push({ primary: arr[0], dups: arr.slice(1) });
    }
    setContactDupes(groups);
    if (groups.length === 0) showUndo(labels.contactNoDuplicates);
  }
  async function mergeDupeGroup(group: { primary: ContactFull; dups: ContactFull[] }) {
    if (!activeAccount || contactsBusy) return;
    if ((await showDialog({ kind: "confirm", message: labels.contactConfirmMerge(group.dups.length, group.primary.display_name || group.primary.emails[0] || labels.contactNoName) })) !== "ok")
      return;
    const done = startBusy();
    mergeContacts(
      activeAccount,
      group.primary.resource_name,
      group.dups.map((d) => d.resource_name)
    )
      .then(() => {
        showUndo(labels.contactMerged);
        setContactDupes((prev) => (prev ? prev.filter((g) => g !== group) : prev));
      })
      .catch((e) => setErr(String(e)))
      .finally(() => {
        // Also after a failure: some of the duplicates may be gone.
        reloadAfterChange();
        done();
      });
  }

  const patch = (p: Partial<Editor>) => setEditor((e) => (e ? { ...e, ...p } : e));
  const editorModel = editor && {
    isNew: !editor.resource_name,
    title: editor.resource_name ? labels.contactEditTitle : labels.contactNewTitle,
    submitLabel: editor.resource_name ? labels.contactSave : labels.contactCreate,
    name: editor.name,
    setName: (name: string) => patch({ name }),
    emails: editor.emails,
    setEmail: (i: number, value: string) => patch({ emails: editor.emails.map((v, j) => (j === i ? value : v)) }),
    addEmail: () => patch({ emails: [...editor.emails, ""] }),
    phones: editor.phones,
    setPhone: (i: number, value: string) => patch({ phones: editor.phones.map((v, j) => (j === i ? value : v)) }),
    addPhone: () => patch({ phones: [...editor.phones, ""] }),
    save: saveEditor,
    close: () => setEditor(null),
  };

  return {
    activeAccount,
    /** Contacts in the personal list, before filtering. */
    count: contacts.length,
    query: contactsQuery,
    search,
    busy: contactsBusy,
    /** Nothing to show yet: the first load is running. */
    loading: contactsBusy && contacts.length === 0,
    empty: filtered.length === 0 && extraDir.length === 0,
    emptyText: query ? labels.contactEmptySearch : labels.contactEmpty,
    /** Offer "create your first contact" on an empty, unfiltered list. */
    offerFirstContact: !query,
    contacts: filtered.map((c) => ({
      id: c.resource_name,
      contact: c,
      name: c.display_name || labels.contactNoName,
      initial: initialOf(c.display_name || c.emails[0] || ""),
      color: colorOf(c.emails[0] || c.display_name),
      email: c.emails[0] || "",
      /** Whether there is an address `compose` can write to. */
      canEmail: !!c.emails[0],
      detail: c.phones[0] || c.org || "",
      compose: () => emailContact(c.emails[0] || ""),
      edit: () => startEdit(c),
      remove: () => removeContact(c),
    })),
    /** People from the directory who are not in the personal list. */
    directory: extraDir.map((r) => ({
      id: r.email,
      name: r.name || r.email,
      email: r.email,
      photoUrl: r.photo_url,
      initial: initialOf(r.name || r.email),
      color: colorOf(r.email),
      compose: () => emailContact(r.email),
      add: () => setEditor({ resource_name: "", etag: "", name: r.name || "", emails: [r.email], phones: [""] }),
    })),
    /** Null until "find duplicates" runs, and again once dismissed. */
    duplicates: contactDupes && contactDupes.map((g) => ({
      id: g.primary.resource_name,
      name: g.primary.display_name || g.primary.emails[0],
      initial: initialOf(g.primary.display_name || g.primary.emails[0]),
      color: colorOf(g.primary.emails[0] || g.primary.display_name),
      summary: labels.contactCopies(g.dups.length + 1, g.primary.emails[0]),
      merge: () => mergeDupeGroup(g),
    })),
    dismissDuplicates: () => setContactDupes(null),
    findDuplicates,
    exportContacts,
    importAccept: CONTACT_IMPORT_ACCEPT,
    importFile,
    startCreate,
    /** The create/edit dialog, or null. */
    editor: editorModel,
  };
}

/** The sidebar's contact groups. It loads them on mount and on account change. */
export function useContactsNavModel() {
  const { listContactGroups } = useWorkspaceClient();
  const activeAccount = useWorkspaceState((s) => s.activeAccount);
  const contactGroups = useWorkspaceState((s) => s.contactGroups);
  const setContactGroups = useWorkspaceState((s) => s.setContactGroups);
  const groupLoads = latestFor(useWorkspaceHost().useState, "contactGroups");

  useEffect(() => {
    if (groupLoads.switched(activeAccount)) setContactGroups([]);
    const isLatest = groupLoads.take();
    if (!activeAccount) return;
    listContactGroups(activeAccount)
      .then((groups) => {
        if (isLatest()) setContactGroups(groups);
      })
      .catch(() => {
        if (isLatest()) setContactGroups([]);
      });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- setContactGroups is a store setter with unstable identity; tracking it would refetch contact groups on every render instead of only on account change.
  }, [activeAccount]);

  return {
    groups: contactGroups,
    /** Each group with the count its row badges: its member count, or null when it has no members. */
    groupRows: contactGroups.map((g) => ({ ...g, count: g.member_count > 0 ? g.member_count : null })),
  };
}
