import { AudioLines, Check, Images, Link2, Plus, Text, Video } from "lucide-react";
import type {
  AudioQuality,
  MediaSpec,
  ProfileImagesResponse,
  VideoQuality,
} from "../contract.js";
import { invoke } from "../lib/ipc/index.js";
import type { PlaylistResponse } from "../lib/playlistUrl.js";
import type { MediaMode } from "../lib/mediaSelection.js";
import {
  usePasteBarController,
  type PasteBarClient,
  type PasteBarLabels,
} from "../controllers/usePasteBarController.js";
import { libraryAppName as hostAppName } from "../../host.js";

export type PasteBarHelpLabels = PasteBarLabels & {
  /** The draft is a local file and the output needs a link. */
  needsLink: string;
  /** The source has no video or images. */
  audioOnly: string;
};

type PasteBarProps = {
  onAdd: (inputs: string[], media?: MediaSpec) => Promise<boolean> | boolean;
  onPickFiles: () => void;
  submitBlocked?: boolean;
  /** Free-tier click on the + Transcript pill → open Settings at the Pro
   *  section (combined download+transcript is a Pro surface). */
  onOpenPro?: () => void;
  /** Pro entitlement (the host's licence state). */
  pro?: boolean;
  /** Starting output and qualities (the host's stored preferences). */
  defaults?: { output?: MediaMode; videoQuality?: VideoQuality; audioQuality?: AudioQuality };
  labels: PasteBarHelpLabels;
};
const OUTPUT_MODES = [
  { value: "transcribe", label: "Transcribe", Icon: Text },
  { value: "audio", label: "Audio", Icon: AudioLines },
  { value: "video", label: "Video + audio", Icon: Video },
  { value: "images", label: "Save images", Icon: Images },
] as const;

const PASTE_CLIENT: PasteBarClient = {
  submitProfileImages: (url) => invoke<ProfileImagesResponse>("submit_profile_images", { url }),
  submitPlaylist: (url, media) => invoke<PlaylistResponse>("submit_playlist", { url, media }),
  signIn: (platform, url) => invoke("sign_in", { platform, url }),
};

export function PasteBar({
  onAdd,
  onPickFiles,
  submitBlocked = false,
  onOpenPro,
  pro = false,
  defaults,
  labels,
}: PasteBarProps) {
  const {
    draftRef,
    draft,
    setDraft,
    focused,
    setFocused,
    submitting,
    profileStatus,
    profileError,
    authPrompt,
    withTranscript,
    setWithTranscript,
    mediaMode,
    setVideoQuality,
    audioQuality,
    setAudioQuality,
    effectiveVideoQuality,
    modeUnavailable,
    unavailable,
    unavailableReason,
    outputSegments,
    imageFallback,
    addDraft,
    openAuthSignIn,
    retryAuthProfile,
  } = usePasteBarController({
    client: PASTE_CLIENT,
    onAdd,
    submitBlocked,
    pro,
    defaults,
    labels,
  });
  const help =
    unavailableReason === "local"
      ? labels.needsLink
      : unavailableReason === "audio_only"
        ? labels.audioOnly
        : null;
  return (
    <div className="entry">
      <div className="addr" data-submit-blocked={submitBlocked ? "true" : "false"}>
        <Link2 className="glyph" size={15} aria-hidden="true" />
        <textarea
          ref={draftRef}
          rows={1}
          value={draft}
          disabled={submitBlocked}
          aria-label="Paste links, file paths, or screenshots"
          placeholder="Paste links or drop files"
          onChange={(event) => setDraft(event.currentTarget.value)}
          onFocus={() => setFocused(true)}
          onBlur={() => setFocused(false)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.shiftKey) {
              event.preventDefault();
              void addDraft();
            }
          }}
        />
        <button
          type="button"
          className="files"
          disabled={submitBlocked || submitting || modeUnavailable}
          aria-label={
            draft.trim() ? "Add pasted sources to queue" : "Choose image, PDF, or media files"
          }
          title={draft.trim() ? "Add to queue (Enter)" : "Choose Files"}
          onClick={() => (draft.trim() ? void addDraft() : onPickFiles())}
        >
          <Plus size={14} />
        </button>
        {focused && draft.trim() && (
          <div className="suggest show">
            {help ? (
              <p className="sg-head" role="alert">
                {help}
              </p>
            ) : (
              <button
                type="button"
                className="sg"
                disabled={submitBlocked || submitting}
                onMouseDown={(event) => event.preventDefault()}
                onClick={() => void addDraft()}
              >
                <Link2 size={16} />
                <span className="tx">
                  <b>
                    Add{" "}
                    {draft.split(/\r?\n/).filter((line) => line.trim()).length > 1
                      ? "links"
                      : "link"}
                  </b>
                  <small>{draft}</small>
                </span>
                <span className="k">Enter ↵</span>
              </button>
            )}
            {!help && <p className="sg-hint">Shift + Enter adds another link</p>}
          </div>
        )}
      </div>
      <div className="outseg" {...outputSegments.groupProps} data-media-mode={mediaMode}>
        {OUTPUT_MODES.map(({ value, label, Icon }) => (
          <button
            key={value}
            type="button"
            {...outputSegments.getOptionProps(value)}
            aria-label={label}
            disabled={submitBlocked || unavailable(value)}
            title={unavailable(value) ? "This source cannot provide this download format" : label}
          >
            <Icon className="ic" size={14} />
            <span>{label}</span>
          </button>
        ))}
      </div>
      {mediaMode === "audio" && (
        <select
          className="qbtn"
          aria-label="Audio quality"
          disabled={submitBlocked}
          value={audioQuality}
          onChange={(event) => setAudioQuality(event.currentTarget.value as AudioQuality)}
        >
          <option value="best">Best quality</option>
          <option value="compact">Smaller file</option>
        </select>
      )}
      {mediaMode === "video" && (
        <select
          className="qbtn"
          aria-label="Video quality"
          disabled={submitBlocked}
          value={effectiveVideoQuality}
          onChange={(event) => setVideoQuality(event.currentTarget.value as VideoQuality)}
        >
          <option value="p720">720p</option>
          <option value="p1080">1080p</option>
          <option value="p2160" disabled={!pro}>
            4K{pro ? "" : " (Pro)"}
          </option>
          <option value="source" disabled={!pro}>
            Best available{pro ? "" : " (Pro)"}
          </option>
        </select>
      )}
      {(mediaMode === "audio" || mediaMode === "video") && (
        <label
          className="xpill"
          data-checked={withTranscript}
          data-disabled={submitBlocked}
          title={
            pro
              ? "Transcribe while downloading"
              : `Transcript + download needs ${hostAppName()} Pro`
          }
        >
          <input
            type="checkbox"
            className="xpill-input"
            checked={withTranscript}
            disabled={submitBlocked}
            aria-label="+ Transcript"
            onChange={() => {
              if (pro) {
                setWithTranscript((on) => !on);
              } else {
                onOpenPro?.();
              }
            }}
          />
          <span className="xpill-check" aria-hidden="true">
            <Check size={10} strokeWidth={3} />
          </span>
          <span>Transcript</span>
          {!pro && <span className="xpill-pro">Pro</span>}
        </label>
      )}
      {profileStatus && (
        <span className="intake-error" role="status">
          {profileStatus}
        </span>
      )}
      {profileError && (
        <span className="intake-error" role="alert">
          {profileError}
        </span>
      )}
      {authPrompt && (
        <span className="intake-error" role="alert">
          Sign in to {authPrompt.platform} to save this profile&rsquo;s images.{" "}
          <button
            type="button"
            onClick={openAuthSignIn}
          >
            Sign in
          </button>{" "}
          <button
            type="button"
            onClick={retryAuthProfile}
          >
            I&rsquo;ve signed in
          </button>
        </span>
      )}
      {imageFallback && (
        <span className="intake-error" role="status">
          Images not available for this link &mdash; transcribing
        </span>
      )}
      {help && !focused && (
        <span className="intake-error" role="alert">
          {help}
        </span>
      )}
    </div>
  );
}
