import { useState } from "react";

const CLAMP_CHARS = 160;
const CLAMP_LINES = 3;

export default function ClampedText({
  text,
  label,
  className,
}: {
  text: string;
  label: string;
  className?: string;
}) {
  const [expanded, setExpanded] = useState(false);
  const long = text.length > CLAMP_CHARS || text.split("\n").length > CLAMP_LINES;
  return (
    <div className="min-w-0">
      <p
        className={`m-0 whitespace-pre-wrap break-words ${className ?? ""} ${
          long ? (expanded ? "max-h-60 overflow-auto" : "line-clamp-3") : ""
        }`}
      >
        {text}
      </p>
      {long ? (
        <button
          type="button"
          className="cursor-pointer border-0 bg-transparent p-0 text-[12px] font-medium text-text-3 underline hover:text-text-2"
          aria-expanded={expanded}
          aria-label={`${expanded ? "Show less" : "Show more"} of ${label}`}
          onClick={() => setExpanded((value) => !value)}
        >
          {expanded ? "Show less" : "Show more"}
        </button>
      ) : null}
    </div>
  );
}
