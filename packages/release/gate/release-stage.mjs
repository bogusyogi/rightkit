// These stages moved out of Gate. Preserve the user's choice of host, release, provider and tier.
export function releaseStageAdvice(stage) {
  switch (stage) {
    case "package": return "use right-release package --platform mac|win after gate build";
    case "qualify": return "use right-release qa --stage installed --platform mac|win --release <sealed-id>";
    case "release": return "use right-release ship --no-upload --platform mac|win, then right-release publish-update (private R2) or right-release upload (public GitHub) with --release <sealed-id> --platform mac|win --tier patch|update";
    default: return null;
  }
}
