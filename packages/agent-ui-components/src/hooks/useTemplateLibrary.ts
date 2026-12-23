import { useCallback, useEffect, useState } from "react";
import type { PromptTemplate } from "@rightkit/agent-ui-core/lib/promptTemplates/templates";
import { BUILT_IN_ROLES } from "@rightkit/agent-ui-core/lib/promptTemplates/roles";
import { BUILT_IN_STYLES } from "@rightkit/agent-ui-core/lib/promptTemplates/styles";
import {
  compilePrompt,
  EMPTY_FIELDS,
  type ComposerFields,
} from "@rightkit/agent-ui-core/lib/promptTemplates/compilePrompt";

function compileTemplate(template: PromptTemplate): string {
  const fields = template.fields;
  const roleIds = [...new Set([...template.recommendedRoles, ...(fields.roleIds ?? [])])];
  const styleSelections = [...template.recommendedStyles, ...(fields.styleSelections ?? [])];
  const completeFields: ComposerFields = {
    ...EMPTY_FIELDS,
    ...fields,
    roleIds,
    styleSelections,
  };
  return compilePrompt(completeFields, BUILT_IN_ROLES, BUILT_IN_STYLES);
}

function isPromptTemplate(value: unknown): value is PromptTemplate {
  if (!value || typeof value !== "object") return false;
  const candidate = value as Partial<PromptTemplate>;
  return (
    typeof candidate.id === "string" &&
    typeof candidate.name === "string" &&
    typeof candidate.category === "string" &&
    typeof candidate.builtIn === "boolean" &&
    Array.isArray(candidate.recommendedRoles) &&
    candidate.recommendedRoles.every((role) => typeof role === "string") &&
    Array.isArray(candidate.recommendedStyles) &&
    typeof candidate.fields === "object" &&
    candidate.fields !== null
  );
}

function importedTemplates(value: unknown): PromptTemplate[] {
  const source = Array.isArray(value)
    ? value
    : value && typeof value === "object" && "templates" in value
      ? (value as { templates?: unknown }).templates
      : [];
  if (!Array.isArray(source)) return [];
  return source.filter(isPromptTemplate).map((template) => ({ ...template, builtIn: false }));
}

export function downloadJson(filename: string, value: unknown): void {
  if (typeof document === "undefined") return;
  const blob = new Blob([JSON.stringify(value, null, 2)], { type: "application/json" });
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = filename;
  link.click();
  URL.revokeObjectURL(url);
}

interface BuiltInTemplatesLoad {
  templates: PromptTemplate[];
  failure: string | null;
}

const builtInTemplatesLoad: Promise<BuiltInTemplatesLoad> = import("@rightkit/agent-ui-core/lib/promptTemplates/templates")
  .then((module): BuiltInTemplatesLoad => ({ templates: module.BUILT_IN_TEMPLATES, failure: null }))
  .catch((error: unknown): BuiltInTemplatesLoad => ({
    templates: [],
    failure: error instanceof Error ? error.message : String(error),
  }));

/** The prompt template library: built-in and imported templates, pins, groups and the picker's open state. */
export function useTemplateLibrary(changeComposer: (text: string) => void) {
  const [userTemplates, setUserTemplates] = useState<PromptTemplate[]>([]);
  const [builtInTemplates, setBuiltInTemplates] = useState<PromptTemplate[]>([]);
  const [builtInTemplatesFailure, setBuiltInTemplatesFailure] = useState<string | null>(null);
  useEffect(() => {
    let cancelled = false;
    void builtInTemplatesLoad.then((result) => {
      if (cancelled) return;
      setBuiltInTemplates(result.templates);
      setBuiltInTemplatesFailure(result.failure);
    });
    return () => {
      cancelled = true;
    };
  }, []);
  const [templatePickerOpen, setTemplatePickerOpen] = useState(false);
  const [pinnedTemplateIds, setPinnedTemplateIds] = useState<Set<string>>(() => new Set());
  const [templateGroups, setTemplateGroups] = useState<string[]>([]);
  const toggleTemplatePicker = useCallback(() => setTemplatePickerOpen((open) => !open), []);
  const selectTemplate = useCallback(
    (template: PromptTemplate) => changeComposer(compileTemplate(template)),
    [changeComposer],
  );
  const toggleTemplatePin = useCallback((id: string) => {
    setPinnedTemplateIds((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }, []);
  const createTemplateGroup = useCallback((name: string) => {
    setTemplateGroups((current) => (current.includes(name) ? current : [...current, name]));
  }, []);
  const renameTemplateGroup = useCallback((oldName: string, newName: string) => {
    setTemplateGroups((current) => current.map((name) => (name === oldName ? newName : name)));
    setUserTemplates((current) =>
      current.map((template) =>
        template.group === oldName ? { ...template, group: newName } : template,
      ),
    );
  }, []);
  const deleteTemplateGroup = useCallback((name: string) => {
    setTemplateGroups((current) => current.filter((group) => group !== name));
    setUserTemplates((current) =>
      current.map((template) =>
        template.group === name ? { ...template, group: undefined } : template,
      ),
    );
  }, []);
  const moveTemplateToGroup = useCallback((templateId: string, group: string | null) => {
    setUserTemplates((current) =>
      current.map((template) =>
        template.id === templateId ? { ...template, group: group ?? undefined } : template,
      ),
    );
  }, []);
  const deleteUserTemplate = useCallback((id: string) => {
    setUserTemplates((current) => current.filter((template) => template.id !== id));
    setPinnedTemplateIds((current) => {
      const next = new Set(current);
      next.delete(id);
      return next;
    });
  }, []);
  const importTemplateBundle = useCallback(async (file: File) => {
    try {
      const parsed = JSON.parse(await file.text()) as unknown;
      const imported = importedTemplates(parsed);
      if (imported.length) setUserTemplates((current) => [...current, ...imported]);
    } catch {
      // A bundle that does not parse imports nothing.
    }
  }, []);
  return {
    templatePickerOpen,
    setTemplatePickerOpen,
    userTemplates,
    builtInTemplates,
    builtInTemplatesFailure,
    setBuiltInTemplatesFailure,
    pinnedTemplateIds,
    templateGroups,
    toggleTemplatePicker,
    selectTemplate,
    toggleTemplatePin,
    createTemplateGroup,
    renameTemplateGroup,
    deleteTemplateGroup,
    moveTemplateToGroup,
    deleteUserTemplate,
    importTemplateBundle,
  };
}
