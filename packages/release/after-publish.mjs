import { recordPublishedVersion } from "./artifact-storage.mjs";
import { retainAfterPublish } from "./publish-retention.mjs";

// After a live publication: the version record, then retention. A record that fails does not stop retention and does not turn
// the live publication into a failed one; the note says what is missing. A retention failure still fails, as "published, but ...".
export function afterPublishR({ recordArgs, retainArgs, record = recordPublishedVersion, retain = retainAfterPublish, warn = (line) => console.error(line) }) {
  let note = null;
  try { record(recordArgs); }
  catch (error) {
    note = `published; the version record was not written (${error.message}). The publication is live; the record is missing until it is written by hand.`;
    warn(note);
  }
  try { retain(retainArgs); }
  catch (error) { throw new Error(`published, but ${error.message}`); }
  return { recorded: note === null };
}
