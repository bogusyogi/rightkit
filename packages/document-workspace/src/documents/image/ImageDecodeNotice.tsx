// Plain-words notice shown over the picture when the native decode of a TIFF, HEIC or very large
// image fails. The text comes from the host's error message; nothing is hidden or replaced.
export function ImageDecodeNotice({ error }: { error: string | null }) {
  if (!error) return null;
  return (
    <div
      role="alert"
      className="pointer-events-none absolute inset-x-0 top-3 mx-auto w-fit max-w-[80%] rounded-lg bg-panel px-3 py-2 font-sans text-chrome-sm text-paper ring-1 ring-inset ring-line"
    >
      {error}
    </div>
  );
}
