import { recordPublishedVersion } from "./artifact-storage.mjs";

// The publication is live before this runs: a failure here is reported as a live publish that is not recorded.
export function recordAfterPublishR(args, record = recordPublishedVersion) {
  try { return record(args); }
  catch (error) { throw new Error(`published, but not recorded: ${error.message}`); }
}
