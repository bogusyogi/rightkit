import { useEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import type { SkillItem } from "@rightkit/agent-ui-core/lib/types";

function filterSkills(skills: SkillItem[], query: string): SkillItem[] {
  const trimmed = query.trim().toLowerCase();
  if (!trimmed) return skills;
  return skills.filter((skill) => {
    const haystack = [skill.name, skill.slug, skill.description, skill.trigger, skill.category]
      .filter(Boolean)
      .join(" ")
      .toLowerCase();
    return haystack.includes(trimmed);
  });
}

/** Skills picker: open state, filtering and keyboard selection. */
export function useSkillsPicker({ skills, onInsert }: { skills: SkillItem[]; onInsert: (skill: SkillItem) => void }) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const chipButtonRef = useRef<HTMLButtonElement | null>(null);
  const searchRef = useRef<HTMLInputElement | null>(null);

  const filtered = useMemo(() => filterSkills(skills, query), [skills, query]);
  const totalCount = skills.length;

  useEffect(() => {
    if (!open) return;
    searchRef.current?.focus();
  }, [open]);

  function handleChipClick() {
    setOpen((value) => !value);
    setQuery("");
    setActiveIndex(0);
  }

  function handleKeyDownOnList(event: KeyboardEvent<HTMLElement>) {
    if (filtered.length === 0) return;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setActiveIndex((index) => (index + 1) % filtered.length);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setActiveIndex((index) => (index - 1 + filtered.length) % filtered.length);
    } else if (event.key === "Enter") {
      event.preventDefault();
      const next = filtered[activeIndex];
      if (next) {
        onInsert(next);
        setOpen(false);
      }
    } else if (event.key === "Home") {
      event.preventDefault();
      setActiveIndex(0);
    } else if (event.key === "End") {
      event.preventDefault();
      setActiveIndex(filtered.length - 1);
    }
  }

  function handleInsert(skill: SkillItem) {
    onInsert(skill);
    setOpen(false);
  }

  return {
    open,
    setOpen,
    query,
    setQuery,
    activeIndex,
    setActiveIndex,
    chipButtonRef,
    searchRef,
    filtered,
    totalCount,
    handleChipClick,
    handleKeyDownOnList,
    handleInsert,
  };
}
