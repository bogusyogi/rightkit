// Settings · Agents — pair the local mailright-engine agent, set its profile (read only, draft,
// or send with approval), revoke it, and read the agent audit log. Pairing is always read-only.
// The pairing key is written to the OS credential store by the app and never reaches this view.
// GAP: react-shell has no Select, so the profile picker stays a native select.
// The behaviour is useAgentsSettingsModel; this file is its packaged markup.
import { SettingRow, SettingsGroup } from "@rightkit/settings-ui/core";
import { Badge, Button, Input, Toggle, Select } from "@rightkit/react-shell/react";
import type { AgentProfile } from "@rightkit/mail-ui/lib/ipc";
import { useAgentsSettingsModel } from "../hooks/useAgentsSettingsModel.js";
import { SettingsAgentsAudit } from "./SettingsAgentsAudit.js";
import { hostAppName } from "../../appName.js";

const KEY_NOTICE =
  "The pairing key is stored in this computer's credential store. Any program running under your user account can read it. Revoke an agent here to stop it.";

export function SettingsAgentsSection() {
  const model = useAgentsSettingsModel();
  const { busy, pairing, audit, fileNote, exportNote } = model;

  return (
    <>
      <SettingsGroup title="Agents" description={model.description}>
        {model.agents.map((a) => (
          <SettingRow
            key={a.id}
            id={`agents.${a.id}`}
            label={
              <>
                {a.name}{" "}
                <Badge tone={a.revoked ? "neutral" : "ok"}>{a.status}</Badge>
              </>
            }
            searchText={`agent ${a.name} ${a.scopes.join(" ")}`}
            description={
              <>
                {a.scopesText}
                {a.sendNotice && <> · {a.sendNotice}</>}
              </>
            }
            stacked
          >
            {!a.revoked && (
              <div className="flex flex-wrap items-center gap-2">
                <Select
                  value={a.profile}
                  disabled={busy}
                  label={`Profile for ${a.name}`}
                  options={model.profiles}
                  onChange={(v) => a.setProfile?.(v as AgentProfile)}
                />
                {a.giveFile && (
                  <Button
                    size="sm"
                    variant="secondary"
                    onClick={() => a.giveFile?.()}
                    disabled={busy}
                    aria-label={`Give ${a.name} a file`}
                  >
                    Give a file…
                  </Button>
                )}
                <Button
                  size="sm"
                  variant="danger"
                  onClick={() => a.revoke?.()}
                  disabled={busy}
                  aria-label={`Revoke ${a.name}`}
                >
                  Revoke
                </Button>
              </div>
            )}
          </SettingRow>
        ))}
        {fileNote && <SettingRow id="agents.fileNote" label={<span role="status">{fileNote}</span>} searchText="agent file" />}
        <SettingRow
          id="agents.labelDrafts"
          label="Label drafts made by agents"
          description={'Adds the Gmail label "Agent draft" to drafts an agent creates. The label is visible in Gmail, so it shows that an agent made the draft.'}
        >
          <Toggle
            label="Label drafts made by agents"
            checked={model.labelDrafts}
            disabled={busy}
            onChange={(on) => model.setLabelDrafts(on)}
          />
        </SettingRow>
        <SettingRow
          id="agents.exports"
          label="Exported attachments"
          description={`An agent can save attachments to a folder ${hostAppName()} owns, up to 25 MB a file and 200 MB per agent. Nothing there is deleted until you clear it. ${exportNote} "Give a file" copies a file you choose into the same folder so the agent can attach it to a draft (18 MB at most); the agent never names a path on your computer.`}
        >
          <Button size="sm" variant="secondary" onClick={model.clearExports} disabled={busy}>
            Clear exported attachments
          </Button>
        </SettingRow>
      </SettingsGroup>

      <Input
        ref={model.fileInput.ref}
        type="file"
        style={{ display: "none" }}
        aria-hidden="true"
        tabIndex={-1}
        onChange={model.fileInput.onChange}
      />

      <SettingsGroup title="Pair local agent" description={KEY_NOTICE}>
        <SettingRow id="agents.pairName" label="Agent name" keywords={["pair", "new"]}>
          <Input
            aria-label="Agent name"
            value={pairing.name}
            maxLength={80}
            onChange={(e) => pairing.setName(e.target.value)}
          />
        </SettingRow>
        {pairing.accounts.map((acct) => (
          <SettingRow
            key={acct.id}
            id={`agents.pairAccount.${acct.id}`}
            label={acct.id}
            description="The agent may read this account."
            searchText={`pair agent account ${acct.id}`}
          >
            <Toggle
              label={`Agent may read ${acct.id}`}
              checked={acct.chosen}
              onChange={() => acct.toggle()}
            />
          </SettingRow>
        ))}
        <SettingRow id="agents.pair" label="Pair the agent">
          <Button size="sm" variant="primary" onClick={pairing.pair} disabled={!pairing.canPair}>
            Pair local agent
          </Button>
        </SettingRow>
      </SettingsGroup>

      <SettingsAgentsAudit rows={audit.rows} more={audit.more} onLoadMore={audit.loadMore} />
    </>
  );
}
