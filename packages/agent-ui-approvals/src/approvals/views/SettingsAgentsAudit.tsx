// Settings · Agents — the agent activity log.
import { SettingRow, SettingsGroup } from "@rightkit/settings-ui/core";
import { Button, Table, TableBody, TableCell, TableHead, TableHeaderCell, TableRow } from "@rightkit/react-shell/react";
import type { AgentAuditRow } from "@rightkit/mail-ui/lib/ipc";
import { agentAuditEntry } from "../lib/agentLabels.js";

export function SettingsAgentsAudit({
  rows,
  more,
  onLoadMore,
}: {
  rows: AgentAuditRow[];
  more: boolean;
  onLoadMore: () => void;
}) {
  return (
    <SettingsGroup title="Agent activity" description={rows.length === 0 ? "No activity yet." : undefined}>
      {rows.length > 0 && (
        <SettingRow id="agents.activity" label="Activity log" keywords={["audit", "history"]} stacked>
          <Table label="Agent activity log" style={{ width: "100%" }}>
            <TableHead>
              <TableRow>
                <TableHeaderCell>Time</TableHeaderCell>
                <TableHeaderCell>Agent</TableHeaderCell>
                <TableHeaderCell>Account</TableHeaderCell>
                <TableHeaderCell>Action</TableHeaderCell>
                <TableHeaderCell>Result</TableHeaderCell>
                <TableHeaderCell>Details</TableHeaderCell>
              </TableRow>
            </TableHead>
            <TableBody>
              {rows.map(agentAuditEntry).map((r) => (
                <TableRow key={r.id}>
                  <TableCell>{r.time}</TableCell>
                  <TableCell>{r.agent}</TableCell>
                  <TableCell>{r.account}</TableCell>
                  <TableCell>{r.action}</TableCell>
                  <TableCell>{r.result}</TableCell>
                  <TableCell>{r.details}</TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </SettingRow>
      )}
      {more && (
        <SettingRow id="agents.more" label="Older activity">
          <Button size="sm" variant="secondary" onClick={onLoadMore}>
            Load more
          </Button>
        </SettingRow>
      )}
    </SettingsGroup>
  );
}
