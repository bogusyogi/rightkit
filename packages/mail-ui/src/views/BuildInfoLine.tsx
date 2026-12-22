import { useBuildInfo } from "../models/useMailOverlays.js";

/** One compact line naming this build: version, channel, short commit, date. */
export function BuildInfoLine() {
  const build = useBuildInfo();
  if (!build) return null;
  const { info, date } = build;
  return (
    <p className="hint" data-testid="build-info-line" title={info.commit}>
      Build: v{info.version} · {info.channel}
      {info.overrides ? " (overrides)" : ""} · <code>{info.commit_short}</code>
      {info.dirty ? "+dirty" : ""} · {date}
    </p>
  );
}
