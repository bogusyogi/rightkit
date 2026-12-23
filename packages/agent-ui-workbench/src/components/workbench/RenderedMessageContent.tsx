import VirtualizedCodeBlock, { type CodeLine } from "../VirtualizedCodeBlock.js";
import MarkdownText from "./LazyMarkdownText.js";
import type { MarkdownTextLook } from "./MarkdownText.js";
import { splitFencedCodeBlocks } from "./transcriptParsing.js";
import Icon from "@rightkit/agent-ui-core/components/Icon";
import { parseBracketedNotice } from "@rightkit/agent-ui-core/lib/messageNotices";

export interface RenderedMessageLook {
  root?: string;
  /** When set, every code block is framed by a div with these classes. */
  codeFrame?: string;
  markdown?: MarkdownTextLook;
}

export default function RenderedMessageContent({ content, look }: { content: string; look?: RenderedMessageLook }) {
  // A message whose whole body is a single bracketed machine notice (the
  // bounded-run loop-safety gate and friends) is status, not an answer — render
  // it as a dim, quiet line instead of styling it like prose (UI-ISSUES §13).
  const notice = parseBracketedNotice(content || "");
  if (notice) {
    return (
      <div className="flex items-start gap-2 text-[13px] leading-[1.5] text-text-3">
        <span className="mt-[2px] flex-shrink-0 opacity-70">
          <Icon name="alert" size={13} />
        </span>
        <span className="min-w-0">{notice}</span>
      </div>
    );
  }

  const segments = splitFencedCodeBlocks(content || "(empty message)");
  return (
    <div className={look?.root ?? "flex flex-col gap-3 text-[14px] text-text-2 leading-[1.55]"}>
      {segments.map((segment) => {
        const key = `${segment.kind}-${segment.kind === "code" ? segment.code : segment.text}`;
        if (segment.kind === "code") {
          const block = (
            <VirtualizedCodeBlock
              key={key}
              lines={segment.code.split("\n").map((text): CodeLine => ({ text }))}
              language={segment.language}
              showLineNumbers={false}
            />
          );
          return look?.codeFrame ? (
            <div key={key} className={look.codeFrame}>
              {block}
            </div>
          ) : (
            block
          );
        }
        const text = segment.text;
        if (!text.trim()) return null;
        return <MarkdownText key={key} text={text} look={look?.markdown} />;
      })}
    </div>
  );
}
