import { TEMPLATE_CATEGORIES, type TemplateCategory } from "@rightkit/agent-ui-core/lib/promptTemplates/templateCategories";
import type { PromptTemplate } from "@rightkit/agent-ui-core/lib/promptTemplates/templates";
import { useDismiss } from "@rightkit/platform-ui/headless";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

export type TemplatePickerTab = "built-in" | "my-templates";

/** Only a user's own template can be moved, exported or deleted, so only it has a move menu. */
export function templateRowState(template: Pick<PromptTemplate, "id" | "builtIn">, moveMenuId: string | null) {
  const editable = !template.builtIn;
  return { editable, moveMenuOpen: editable && moveMenuId === template.id };
}

/** What a search result is filed under: the user's group, else the built-in category. */
export function templateGroupLabel(template: Pick<PromptTemplate, "group" | "category">): string | undefined {
  return template.group || TEMPLATE_CATEGORIES[template.category]?.label;
}

/** The collapse key of a user group, apart from the category keys. */
export function templateGroupCollapseKey(group: string): string {
  return `group:${group}`;
}

export interface UseTemplatePickerOptions {
  builtInTemplates: PromptTemplate[];
  userTemplates: PromptTemplate[];
  templateGroups: string[];
  pinnedIds: Set<string>;
  open: boolean;
  onToggle: () => void;
  onSelect: (template: PromptTemplate) => void;
  onCreateGroup: (name: string) => void;
  onRenameGroup: (oldName: string, newName: string) => void;
}

/** State and grouping of a prompt-template picker; the host draws it. */
export function useTemplatePicker({
  builtInTemplates,
  userTemplates,
  templateGroups,
  pinnedIds,
  open,
  onToggle,
  onSelect,
  onCreateGroup,
  onRenameGroup,
}: UseTemplatePickerOptions) {
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [search, setSearch] = useState("");
  const [activeTab, setActiveTab] = useState<TemplatePickerTab>("built-in");
  const [hoveredId, setHoveredId] = useState<string | null>(null);
  const [moveMenuId, setMoveMenuId] = useState<string | null>(null);
  const [newGroup, setNewGroup] = useState("");
  const [showNewGroup, setShowNewGroup] = useState(false);
  const [editingGroup, setEditingGroup] = useState<string | null>(null);
  const [editingName, setEditingName] = useState("");
  const buttonRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const newGroupRef = useRef<HTMLInputElement>(null);
  const editGroupRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!open) return;
    setSearch("");
    setMoveMenuId(null);
    setShowNewGroup(false);
    setEditingGroup(null);
    requestAnimationFrame(() => searchRef.current?.focus());
  }, [open]);

  useDismiss(
    (reason) => {
      if (reason === "escape" && search) setSearch("");
      else onToggle();
    },
    { enabled: open, container: panelRef, ignore: [buttonRef], preventDefault: false },
  );

  useEffect(() => {
    if (showNewGroup) requestAnimationFrame(() => newGroupRef.current?.focus());
  }, [showNewGroup]);
  useEffect(() => {
    if (editingGroup) requestAnimationFrame(() => editGroupRef.current?.focus());
  }, [editingGroup]);

  const allTemplates = useMemo(
    () => [...builtInTemplates, ...userTemplates],
    [builtInTemplates, userTemplates],
  );
  const filtered = useMemo(() => {
    const query = search.trim().toLowerCase();
    if (!query) return null;
    const source = activeTab === "built-in" ? builtInTemplates : userTemplates;
    return source.filter((template) => {
      const category = TEMPLATE_CATEGORIES[template.category];
      return [template.name, template.description, category?.label, template.group]
        .filter(Boolean)
        .some((field) => field?.toLowerCase().includes(query));
    });
  }, [activeTab, builtInTemplates, search, userTemplates]);
  const builtInGroups = useMemo(() => {
    const groups = new Map<TemplateCategory, PromptTemplate[]>();
    for (const category of Object.keys(TEMPLATE_CATEGORIES) as TemplateCategory[]) {
      const templates = builtInTemplates.filter((template) => template.category === category);
      if (templates.length) groups.set(category, templates);
    }
    return groups;
  }, [builtInTemplates]);
  const userGroups = useMemo(() => {
    const groups = new Map<string, PromptTemplate[]>(templateGroups.map((group) => [group, []]));
    const ungrouped: PromptTemplate[] = [];
    for (const template of userTemplates) {
      if (!template.group) ungrouped.push(template);
      else groups.set(template.group, [...(groups.get(template.group) ?? []), template]);
    }
    return { groups, ungrouped };
  }, [templateGroups, userTemplates]);
  const pinned = useMemo(() => {
    const byId = new Map(allTemplates.map((template) => [template.id, template]));
    return [...pinnedIds].map((id) => byId.get(id)).filter(Boolean) as PromptTemplate[];
  }, [allTemplates, pinnedIds]);
  const hovered = hoveredId ? allTemplates.find((template) => template.id === hoveredId) : null;

  const toggleCollapsed = useCallback((key: string) => {
    setCollapsed((current) => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }, []);
  const select = useCallback(
    (template: PromptTemplate) => {
      onSelect(template);
      onToggle();
    },
    [onSelect, onToggle],
  );
  const createGroup = useCallback(() => {
    const name = newGroup.trim();
    if (!name) return;
    onCreateGroup(name);
    setNewGroup("");
    setShowNewGroup(false);
  }, [newGroup, onCreateGroup]);
  const renameGroup = useCallback(() => {
    if (!editingGroup) return;
    const name = editingName.trim();
    if (name && name !== editingGroup) onRenameGroup(editingGroup, name);
    setEditingGroup(null);
    setEditingName("");
  }, [editingGroup, editingName, onRenameGroup]);

  const toggleMoveMenu = useCallback((templateId: string) => {
    setMoveMenuId((current) => (current === templateId ? null : templateId));
  }, []);
  const startRename = useCallback((group: string) => {
    setEditingGroup(group);
    setEditingName(group);
  }, []);
  // Pinned templates give way to search results.
  const showPinned = pinned.length > 0 && !search;
  const noSavedTemplates = userTemplates.length === 0 && templateGroups.length === 0;

  return {
    toggleMoveMenu,
    startRename,
    showPinned,
    noSavedTemplates,
    /** There is nothing to export without a template of the user's own. */
    canExportAll: userTemplates.length > 0,
    collapsed,
    toggleCollapsed,
    search,
    setSearch,
    activeTab,
    setActiveTab,
    setHoveredId,
    hovered,
    moveMenuId,
    setMoveMenuId,
    newGroup,
    setNewGroup,
    showNewGroup,
    setShowNewGroup,
    editingGroup,
    setEditingGroup,
    editingName,
    setEditingName,
    buttonRef,
    panelRef,
    searchRef,
    newGroupRef,
    editGroupRef,
    filtered,
    builtInGroups,
    userGroups,
    pinned,
    select,
    createGroup,
    renameGroup,
  };
}
