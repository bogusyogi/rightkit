import { IconButton, NavList, type NavGroup } from "@rightkit/react-shell/react";
import Icon from "../components/Icons.js";
import { FOLDERS, FOLDER_ICON } from "../lib/mail.js";
import type { ThreadRef } from "../lib/ipc.js";
import { CalendarNav, ContactsNav, DriveNav, TasksNav } from "@rightkit/workspace-ui";
import { MailWorkspaceProvider } from "../workspaceViews.js";
import { useMailSidebar } from "../models/useMailSidebar.js";
export { buildLabelTree, selectSidebarFolder, sidebarViewQueries, useSidebarModel } from "./useSidebarModel.js";
export type { SidebarFolderActions, SidebarModelOptions } from "./useSidebarModel.js";

interface Props {
  unreadFor: (id: string) => number;
  applyView: (q: string) => void;
  createLabelUi: () => void;
  dropThreadOnLabel: (ref: ThreadRef, labelId: string, labelName: string) => void;
  openLabel: (id: string) => void;
}

const VIEW_ROWS = {
  unread: { label: "Unread", ariaLabel: "Open Unread view", icon: "mailClosed" },
  attachments: { label: "Has attachments", ariaLabel: "Open Has attachments view", icon: "paperclip" },
  today: { label: "Today", ariaLabel: "Open Today view", icon: "clock" },
};

export function Sidebar(props: Props) {
  const sidebar = useMailSidebar(props);
  const { app, allInboxes, savedSearches, labels } = sidebar;

  const folderGroups: NavGroup[] = [
    {
      items: [
        {
          id: "all",
          label: "All inboxes",
          icon: <Icon name="inboxes" size={17} className="f-ic" />,
          badge: allInboxes.unread > 0 ? allInboxes.unread : undefined,
          ariaLabel: `Open All inboxes${allInboxes.unread > 0 ? `, ${allInboxes.unread} unread` : ""}`,
        },
      ],
    },
    {
      items: sidebar.folders.map((f) => {
        const name = FOLDERS.find((x) => x.key === f.id)?.name ?? f.id;
        return {
          id: f.id,
          label: name,
          icon: <Icon name={FOLDER_ICON[f.id]} size={17} className="f-ic" />,
          badge: f.count > 0 ? f.count : undefined,
          ariaLabel: `Open ${name}${f.count > 0 ? `, ${f.count} unread` : ""}`,
        };
      }),
    },
  ];
  const folderActiveId = [allInboxes, ...sidebar.folders].find((f) => f.active)?.id ?? "";
  const viewGroups: NavGroup[] = [
    {
      items: sidebar.views.map(({ id }) => ({
        id,
        label: VIEW_ROWS[id].label,
        ariaLabel: VIEW_ROWS[id].ariaLabel,
        icon: <Icon name={VIEW_ROWS[id].icon} size={16} className="f-ic" />,
      })),
    },
  ];
  const savedGroups: NavGroup[] = [
    {
      items: savedSearches.map((q) => ({
        id: q.query,
        label: q.name,
        ariaLabel: `Run saved search ${q.name}`,
        icon: <Icon name="clock" size={16} className="f-ic" />,
      })),
    },
  ];
  const activeLabelId = labels.find((l) => l.active)?.id ?? "";
  const labelById = new Map(labels.map((l) => [l.id, l]));
  const labelGroups: NavGroup[] = [
    {
      items: labels.map((l) => ({
        id: l.id,
        label: l.name,
        icon: l.hasChildren ? undefined : l.color ? (
          <span className="label-dot" style={{ background: l.color }} aria-hidden="true" />
        ) : (
          <Icon name="tag" size={16} className="f-ic" />
        ),
        badge: l.unread > 0 ? l.unread : undefined,
        ariaLabel: `Open label ${l.path}${l.unread > 0 ? `, ${l.unread} unread` : ""}`,
      })),
    },
  ];

  return (
    <aside className="sidebar">

      {/* Contextual app nav. */}
      {app === "drive" ? (
        <MailWorkspaceProvider><DriveNav /></MailWorkspaceProvider>
      ) : app === "calendar" ? (
        <MailWorkspaceProvider><CalendarNav /></MailWorkspaceProvider>
      ) : app === "contacts" ? (
        <MailWorkspaceProvider><ContactsNav /></MailWorkspaceProvider>
      ) : app === "tasks" ? (
        <MailWorkspaceProvider><TasksNav /></MailWorkspaceProvider>
      ) : app === "settings" ? (
        <div className="appnav settings-nav">
          <div className="labels-head"><span>Settings</span></div>
          <p className="hint nav-hint">Accounts, filters, signatures, security and appearance.</p>
        </div>
      ) : (
        <>
          <div className="sidebar-fixed-nav">
            <NavList
              label="Mailboxes"
              groups={folderGroups}
              activeId={folderActiveId}
              onNavigate={(id) => [allInboxes, ...sidebar.folders].find((f) => f.id === id)?.open()}
              itemProps={(item, { active }) => ({
                className: `${item.id === "all" ? "folder all-inboxes" : "folder"}${active ? " active" : ""}`,
              })}
            />
            {sidebar.views.length > 0 && (
              <>
                <div className="labels-head"><span>Views</span></div>
                <NavList
                  label="Views"
                  groups={viewGroups}
                  activeId=""
                  onNavigate={(id) => sidebar.views.find((v) => v.id === id)?.open()}
                  itemProps={(_item, { active }) => ({ className: `folder${active ? " active" : ""}` })}
                />
              </>
            )}
          </div>

          {savedSearches.length > 0 && (
            <section className="sidebar-saved-searches" aria-label="Saved searches">
              <div className="labels-head">
                <span>Saved searches</span>
              </div>
              <NavList
                label="Saved searches"
                groups={savedGroups}
                activeId=""
                onNavigate={(id) => savedSearches.find((q) => q.query === id)?.open()}
                itemProps={() => ({ className: "folder" })}
                renderItem={(item, _state, row) => (
                  <div className="saved-search-row-wrap" title={item.id}>
                    {row}
                    <IconButton label="Remove saved search"
                      className="saved-search-remove"
                      title="Remove saved search"
                      aria-label={`Remove saved search ${item.label}`}
                      onClick={() => savedSearches.find((q) => q.query === item.id)?.remove()}
                    >
                      x
                    </IconButton>
                  </div>
                )}
              />
            </section>
          )}

          {sidebar.hasLabels && (
            <section className="sidebar-labels" aria-label="Labels">
              <div className="labels-head labels-head--sticky">
                <span>Labels</span>
                <IconButton label="New label"
                  className="labels-add"
                  title="New label"
                  aria-label="New label"
                  onClick={sidebar.createLabel}
                >
                  +
                </IconButton>
              </div>
              {/* Label twisties are per row (renderItem below): NavList's collapsedGroups/renderTwisty act on titled groups only (M2 exception B9). */}
              <NavList
                label="Labels"
                groups={labelGroups}
                activeId={activeLabelId}
                onNavigate={sidebar.openLabel}
                itemProps={(item, { active }) => {
                  const l = labelById.get(item.id);
                  if (!l) return undefined;
                  return {
                    className: `folder label-row${l.dropTarget ? " label-drop-target" : ""}${active ? " active label-active" : ""}`,
                    title: l.path,
                    ...l.dropProps,
                    onContextMenu: l.openContextMenu,
                  };
                }}
                renderItem={(item, _state, row) => {
                  const l = labelById.get(item.id);
                  if (!l) return row;
                  return (
                    <div
                      className="label-row-wrap"
                      style={l.depth ? { paddingLeft: l.depth * 14 } : undefined}
                    >
                      {l.hasChildren && (
                        <IconButton label={l.collapsed ? "Expand" : "Collapse"}
                          className="label-twisty"
                          title={l.collapsed ? "Expand" : "Collapse"}
                          aria-label={l.collapsed ? "Expand" : "Collapse"}
                          onClick={l.toggleCollapsed}
                        >
                          <Icon name={l.collapsed ? "chevron-right" : "chevron-down"} size={14} />
                        </IconButton>
                      )}
                      {row}
                    </div>
                  );
                }}
              />
            </section>
          )}
        </>
      )}

    </aside>
  );
}
