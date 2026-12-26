import JSZip from "jszip";
import { assertDocxWithinBudget, DocxBudgetError } from "./docxBudget.js";

/** One step of JSZip's chunked read. It starts paused. */
interface Worker {
  pipe(next: Worker): Worker;
  on(event: "data", listener: (chunk: { data: { length: number } }) => void): Worker;
  on(event: "end", listener: () => void): Worker;
  on(event: "error", listener: (error: Error) => void): Worker;
  pause(): boolean;
  resume(): boolean;
}

/** What JSZip keeps for a loaded part. Its own read checks the length in an `end` listener that
 *  throws where nothing can catch it, so a part that is not as long as it declares leaves every
 *  promise on that read unsettled. The part is inflated here without that step and compared below.
 *  These are JSZip internals: the package pins one version of it. */
type LoadedPart = JSZip.JSZipObject & {
  /** A plain promise of the empty string for a part that declares no bytes: JSZip never inflates it. */
  _data:
    | Promise<unknown>
    | {
        uncompressedSize: number;
        compression: { uncompressWorker(): Worker };
        getCompressedWorker(): Worker;
      };
};

const refused = () => new DocxBudgetError("this Word document has a part that is not the size it declares; refusing to expand it");

/** The declared-size budget, then every part inflated in chunks that are counted and dropped: a
 *  part is refused as soon as it holds more than it declares, and also when it holds less or
 *  cannot be read. Only then do the declared sizes bound what the editor expands. A file that is
 *  no ZIP at all is left for the editor to report. */
export async function assertDocxSafeToExpand(buffer: ArrayBuffer): Promise<void> {
  assertDocxWithinBudget(buffer);
  let zip: JSZip;
  try {
    zip = await JSZip.loadAsync(buffer);
  } catch {
    return;
  }
  for (const part of Object.values(zip.files) as LoadedPart[]) {
    if (part.dir || part._data instanceof Promise) continue;
    const data = part._data;
    const declared = data.uncompressedSize;
    await new Promise<void>((resolve, reject) => {
      let size = 0;
      const worker = data.getCompressedWorker().pipe(data.compression.uncompressWorker());
      worker
        .on("data", (chunk) => {
          size += chunk.data.length;
          if (size <= declared) return;
          worker.pause();
          reject(refused());
        })
        .on("error", () => reject(refused()))
        .on("end", () => (size === declared ? resolve() : reject(refused())))
        .resume();
    });
  }
}
