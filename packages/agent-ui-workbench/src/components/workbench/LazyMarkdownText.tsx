import { lazy, Suspense } from "react";
import type { MarkdownTextLook } from "./MarkdownText.js";

const MarkdownText = lazy(() => import("./MarkdownText.js"));

export default function LazyMarkdownText({ text, look }: { text: string; look?: MarkdownTextLook }) {
  return (
    <Suspense
      fallback={
        <div className="flex flex-col gap-2">
          <p className="m-0 whitespace-pre-wrap break-words">{text}</p>
        </div>
      }
    >
      <MarkdownText text={text} look={look} />
    </Suspense>
  );
}
