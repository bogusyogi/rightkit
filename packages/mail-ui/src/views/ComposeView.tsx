// ComposeView — extracted from App.tsx (M5). Form interaction comes from the
// `useCompose` hook; the send-dispatch/undo lifecycle (which outlives the
// drawer) stays in App and is passed in as a few lifecycle-trigger props.
import { useRef } from "react";
import Icon from "../components/Icons.js";
import { ComposeEditor } from "../components/ComposeEditor.js";
import { RecipientField } from "../components/RecipientField.js";
import { renderRecipientSuggestions } from "../components/RecipientSuggestions.js";
import { useComposeModel } from "../models/useComposeModel.js";

import { Button, ContextMenu, IconButton, Input, SearchIcon, Select } from "@rightkit/react-shell/react";
interface Props {
  sendCompose: () => void;
  sendComposeArchive: () => void;
  doSaveDraft: (close: boolean) => void;
  scheduleCompose: (whenMs: number) => void;
  closeCompose: () => void;
  scheduleAutosave: () => void;
}

export function ComposeView({
  sendCompose, sendComposeArchive, doSaveDraft, scheduleCompose, closeCompose, scheduleAutosave,
}: Props) {
  const model = useComposeModel();
  const { ai, drive, recipients, schedule, snippets } = model;
  const aiBtnRef = useRef<HTMLButtonElement>(null);
  const snippetBtnRef = useRef<HTMLButtonElement>(null);
  const attachRef = useRef<HTMLInputElement>(null);
  const compose = model.draft;

  // Rendered only when a compose is open (App gates on `compose`); narrow here.
  if (!compose) return null;

  return (
        <div className="compose">
          <div className="compose-head">
            <span>New message</span>
            <IconButton
              label="Close"
              onClick={closeCompose}
            >
              ✕
            </IconButton>
          </div>
          <div className="compose-fields" onInput={scheduleAutosave}>
            <label className="compose-row">
              <span className="cl">From</span>
              <Select
                className="compose-from"
                label="From"
                value={compose.from}
                options={model.fromOptions}
                onChange={model.setFrom}
              />
            </label>
            <label className="compose-row">
              <span className="cl">To</span>
              <RecipientField
                value={compose.to}
                onChange={(v) => recipients.change("to", v)}
                onKeyDown={(e) => recipients.keyDown("to", e)}
                onBlur={recipients.blur}
                placeholder="recipient@example.com"
              >
                {renderRecipientSuggestions(recipients.suggestions("to"))}
              </RecipientField>
              {!compose.showCc && (
                <Button
                  variant="ghost" size="sm"
                  onClick={model.showCcBcc}
                >
                  Cc/Bcc
                </Button>
              )}
            </label>
            {compose.showCc && (
              <>
                <label className="compose-row">
                  <span className="cl">Cc</span>
                  <RecipientField
                    value={compose.cc}
                    onChange={(v) => recipients.change("cc", v)}
                    onKeyDown={(e) => recipients.keyDown("cc", e)}
                    onBlur={recipients.blur}
                  >
                    {renderRecipientSuggestions(recipients.suggestions("cc"))}
                  </RecipientField>
                </label>
                <label className="compose-row">
                  <span className="cl">Bcc</span>
                  <RecipientField
                    value={compose.bcc}
                    onChange={(v) => recipients.change("bcc", v)}
                    onKeyDown={(e) => recipients.keyDown("bcc", e)}
                    onBlur={recipients.blur}
                  >
                    {renderRecipientSuggestions(recipients.suggestions("bcc"))}
                  </RecipientField>
                </label>
              </>
            )}
            <Input
              className="compose-subject"
              value={compose.subject}
              onChange={(e) => model.setSubject(e.target.value)}
              placeholder="Subject"
            />
            <ComposeEditor
              key={model.editor.key}
              ref={model.editor.ref}
              initialHtml={model.editor.initialHtml}
            />
            {compose.attachments.length > 0 && (
              <div className="compose-attachments">
                {compose.attachments.map((a, idx) => (
                  <span className="att-chip" key={idx} title={a.filename}>
                    <Icon name="folder" size={13} />
                    <span className="att-name">{a.filename}</span>
                    <IconButton label="Remove"
                      className="att-x"
                      title="Remove"
                      onClick={() => model.removeAttachment(idx)}
                    >
                      ✕
                    </IconButton>
                  </span>
                ))}
              </div>
            )}
          </div>
          <div className="compose-foot">
            <Button variant="primary" disabled={model.sending} onClick={sendCompose}>
              {model.sending ? "Sending…" : "Send"}
            </Button>
            {model.canSendArchive && (
              <Button
                variant="ghost" size="sm"
                disabled={model.sending}
                title="Send this reply and archive the conversation"
                onClick={sendComposeArchive}
              >
                Send &amp; Archive
              </Button>
            )}
            <Button variant="ghost" size="sm" onClick={() => doSaveDraft(true)}>
              Save draft
            </Button>
            {ai.available && (
              <span className="ai-wrap">
                <Button
                  ref={aiBtnRef}
                  variant="ghost" size="sm"
                  disabled={ai.busy}
                  onClick={ai.toggle}
                  title="AI writing help (BYOK)"
                >
                  {ai.busy ? "AI…" : "AI"}
                </Button>
                {ai.open && aiBtnRef.current && (
                  <ContextMenu
                    anchor={aiBtnRef.current}
                    placement="top-start"
                    label="AI writing help"
                    showLead={false}
                    onClose={ai.close}
                    items={ai.items}
                  />
                )}
              </span>
            )}
            {snippets.items.length > 0 && (
              <span className="ai-wrap">
                <Button
                  ref={snippetBtnRef}
                  variant="ghost" size="sm"
                  onClick={snippets.toggle}
                  title="Insert a saved snippet"
                >
                  Snippets
                </Button>
                {snippets.open && snippetBtnRef.current && (
                  <ContextMenu
                    anchor={snippetBtnRef.current}
                    placement="top-start"
                    label="Snippets"
                    showLead={false}
                    onClose={snippets.close}
                    items={snippets.items}
                  />
                )}
              </span>
            )}
            <Button
              variant="ghost" size="sm"
              onClick={schedule.toggle}
              title="Schedule send"
            >
              Schedule
            </Button>
            {schedule.open && (
              <span className="schedule-inline">
                <Input
                  type="datetime-local"
                  value={schedule.at}
                  onChange={(e) => schedule.setAt(e.target.value)}
                />
                <Button
                  variant="primary" size="sm"
                  onClick={() => schedule.confirm(scheduleCompose)}
                >
                  Set
                </Button>
              </span>
            )}
            <Button variant="ghost" size="sm" onClick={closeCompose}>
              Discard
            </Button>
            {/* Attach — paperclip, pushed to the far right of the footer. */}
            <IconButton label="Attach files" className="attach-btn" style={{ marginLeft: "auto" }} onClick={() => attachRef.current?.click()}>
              <Icon name="paperclip" size={17} />
            </IconButton>
            <Input
              ref={attachRef}
              type="file"
              multiple
              style={{ display: "none" }}
              onChange={(e) => {
                model.addAttachments(e.target.files);
                e.currentTarget.value = "";
              }}
            />
            <span className="ai-wrap">
              <IconButton label="Attach from Drive" className="attach-btn" onClick={drive.toggle}>
                <Icon name="drive" size={17} />
              </IconButton>
              {drive.open && (
                <div className="drive-picker">
                  <div className="drive-picker-head">
                    <IconButton
                      label="Back"
                      disabled={!drive.canGoBack}
                      onClick={drive.back}
                    >
                      <Icon name="chevron-left" size={15} />
                    </IconButton>
                    <span>{drive.title}</span>
                    <IconButton
                      label="Close"
                      onClick={drive.close}
                    >
                      <Icon name="close" size={14} />
                    </IconButton>
                  </div>
                  <div className="drive-picker-search">
                    <Input
                      value={drive.query}
                      onChange={(e) => drive.setQuery(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") drive.search();
                      }}
                      placeholder="Search Drive"
                    />
                    <IconButton label="Search" onClick={drive.search}>
                      <SearchIcon />
                    </IconButton>
                  </div>
                  <div className="drive-picker-list">
                    {drive.loading ? (
                      <div className="drive-picker-empty">Loading…</div>
                    ) : drive.files.length === 0 ? (
                      <div className="drive-picker-empty">No files</div>
                    ) : (
                      drive.files.map((file) => (
                        <Button variant="ghost"
                          className="drive-picker-item"
                          key={file.id}
                          onClick={() => drive.select(file)}
                        >
                          <Icon name={file.is_folder ? "folder" : "doc"} size={15} />
                          <span>{file.name}</span>
                        </Button>
                      ))
                    )}
                  </div>
                </div>
              )}
            </span>
          </div>
        </div>
  );
}
