import { Button, Dialog, SkeletonRows, Input } from "@rightkit/react-shell/react";
// Contacts — a browsable list (parity with contacts.google.com): search +
// full contact list with avatars, a create/edit modal, delete, and the
// import/export/dedupe tools. Behaviour lives in models/contacts.
import { memo, useRef } from "react";
import { Icon } from "../icons.js";
import { AVATAR_COLORS } from "../lib/avatar.js";
import { useContactsModel } from "../models/contacts.js";
import { useViewLabels } from "./viewLabels.js";
import { HostAccountSwitcher, useWorkspaceLook } from "../host.js";
function ContactsViewInner() {
  const look = useWorkspaceLook();
  const model = useContactsModel({ labels: useViewLabels(), avatarPalette: look?.avatarPalette ?? AVATAR_COLORS });
  const { duplicates, editor } = model;
  const fileRef = useRef<HTMLInputElement>(null);
  return (
    <div className="contactsview">
      <div className="contacts-bar">
        <h2 className="workspace-title">Contacts</h2>
        <span className="contacts-count">{model.count}</span>
        <div className="drive-bar-spacer" />
        <Input
          className="workspace-search"
          placeholder="Search contacts & directory…"
          value={model.query}
          onChange={(e) => model.search(e.target.value)}
        />
        <Button variant="ghost" size="sm" disabled={model.busy} onClick={model.exportContacts}>Export</Button>
        <Button variant="ghost" size="sm" disabled={model.busy} onClick={() => fileRef.current?.click()}>Import</Button>
        <Button variant="ghost" size="sm" disabled={model.busy} onClick={model.findDuplicates}>Find duplicates</Button>
        <Button variant="primary" size="sm" onClick={model.startCreate}>
          <Icon name="person-add" size={15} /> Create
        </Button>
        <HostAccountSwitcher />
        <Input
          ref={fileRef}
          type="file"
          accept={model.importAccept}
          style={{ display: "none" }}
          onChange={(e) => {
            const f = e.target.files?.[0];
            if (f) model.importFile(f);
            e.target.value = "";
          }}
        />
      </div>
      <div className="contacts-scroll">
        {duplicates && (
          <div className="dupe-panel">
            <div className="labels-head">
              <span>Duplicates</span>
              <Button variant="ghost" size="sm" onClick={model.dismissDuplicates}>Dismiss</Button>
            </div>
            {duplicates.length === 0 ? (
              <p className="hint">No duplicate contacts.</p>
            ) : (
              duplicates.map((g) => (
                <div className="contact-row" key={g.id}>
                  <span className="contact-av" style={{ background: g.color }}>
                    {g.initial}
                  </span>
                  <span className="contact-name">{g.name}</span>
                  <span className="contact-sub">{g.summary}</span>
                  <Button variant="ghost" size="sm" disabled={model.busy} onClick={g.merge}>Merge</Button>
                </div>
              ))
            )}
          </div>
        )}
        {model.loading ? (
          <SkeletonRows rows={10} />
        ) : model.empty ? (
          <div className="workspace-empty">
            <Icon name="people" size={42} />
            <p className="hint">{model.emptyText}</p>
            {model.offerFirstContact && <Button variant="primary" size="sm" onClick={model.startCreate}>Create your first contact</Button>}
          </div>
        ) : (
          <div className="contacts-list">
            {model.contacts.map((c) => (
              <div className="contact-row" key={c.id}>
                <span className="contact-av" style={{ background: c.color }}>
                  {c.initial}
                </span>
                <span className="contact-name">{c.name}</span>
                <span className="contact-email">{c.email}</span>
                <span className="contact-sub">{c.detail}</span>
                <div className="contact-actions">
                  {c.email && (
                    <Button variant="ghost" size="sm" title="Email" onClick={c.compose}>Email</Button>
                  )}
                  <Button variant="ghost" size="sm" title="Edit" onClick={c.edit}>Edit</Button>
                  <Button variant="danger" size="sm" title="Delete" onClick={c.remove}>Delete</Button>
                </div>
              </div>
            ))}
            {model.directory.length > 0 && (
              <>
                <div className="labels-head"><span>From the directory</span></div>
                {model.directory.map((r) => (
                  <div className="contact-row" key={r.id}>
                    {r.photoUrl ? (
                      <img className="contact-av" src={r.photoUrl} alt="" />
                    ) : (
                      <span className="contact-av" style={{ background: r.color }}>{r.initial}</span>
                    )}
                    <span className="contact-name">{r.name}</span>
                    <span className="contact-email">{r.email}</span>
                    <span className="contact-sub" />
                    <div className="contact-actions">
                      <Button variant="ghost" size="sm" onClick={r.compose}>Email</Button>
                      <Button variant="ghost" size="sm" onClick={r.add}>
                        Add to contacts
                      </Button>
                    </div>
                  </div>
                ))}
              </>
            )}
          </div>
        )}
      </div>
      {editor && (
        <Dialog title={editor.title} width={440} onClose={editor.close}>
            <Input
              className="event-title-input"
              placeholder="Name"
              autoFocus
              value={editor.name}
              onChange={(e) => editor.setName(e.target.value)}
            />
            <div className="ce-field-group">
              <span className="ce-label">Email</span>
              {editor.emails.map((em, i) => (
                <Input
                  key={i}
                  className="workspace-search ce-input"
                  type="email"
                  placeholder="name@example.com"
                  value={em}
                  onChange={(e) => editor.setEmail(i, e.target.value)}
                />
              ))}
              <Button variant="ghost" size="sm" onClick={editor.addEmail}>+ Add email</Button>
            </div>
            <div className="ce-field-group">
              <span className="ce-label">Phone</span>
              {editor.phones.map((ph, i) => (
                <Input
                  key={i}
                  className="workspace-search ce-input"
                  placeholder="+1 555 000 0000"
                  value={ph}
                  onChange={(e) => editor.setPhone(i, e.target.value)}
                />
              ))}
              <Button variant="ghost" size="sm" onClick={editor.addPhone}>+ Add phone</Button>
            </div>
            <div className="ws-form-foot">
              <Button variant="primary" disabled={model.busy} onClick={editor.save}>
                {editor.submitLabel}
              </Button>
              <Button variant="ghost" size="sm" onClick={editor.close}>Cancel</Button>
            </div>
        </Dialog>
      )}
    </div>
  );
}
export const ContactsView = memo(ContactsViewInner);
