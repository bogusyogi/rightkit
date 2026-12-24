import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useSegmentedControl } from "@rightkit/react-shell/headless";
import type {
  AudioQuality,
  MediaSpec,
  ProfileImagesResponse,
  VideoQuality,
} from "../contract.js";
import { formatInvokeError } from "../lib/errorMessage.js";
import { isPlaylistUrl, type PlaylistResponse } from "../lib/playlistUrl.js";
import {
  allowedVideoQuality,
  MEDIA_MODES,
  imageSpecForInputs,
  isProfileUrl,
  mediaKindForInputs,
  mediaSpecForMode,
  needsAuthPlatform,
  splitImageLines,
  type MediaMode,
} from "../lib/mediaSelection.js";

export interface PasteBarClient {
  submitProfileImages: (url: string) => Promise<ProfileImagesResponse>;
  submitPlaylist: (url: string, media?: MediaSpec) => Promise<PlaylistResponse>;
  signIn: (platform: string, url: string) => Promise<unknown>;
}

export interface PasteBarLabels {
  /** Name of the output mode group. */
  output: string;
  /** The notice after the images of a profile were queued. */
  profileQueued: (accepted: ProfileImagesResponse["accepted"], profile: string) => string;
  /** The notice after the videos of a playlist were queued. */
  playlistQueued: (accepted: number, skipped: number) => string;
}

/** Draft, output mode, quality and submit state of a paste bar, with no markup. */
export function usePasteBarController({
  client,
  onAdd,
  submitBlocked = false,
  pro = false,
  defaults,
  labels,
}: {
  client: PasteBarClient;
  onAdd: (inputs: string[], media?: MediaSpec) => Promise<boolean> | boolean;
  submitBlocked?: boolean;
  /** Pro entitlement (the host's licence state). */
  pro?: boolean;
  /** Output and qualities to start with (the host's stored preferences). A changed value is taken over at once. */
  defaults?: { output?: MediaMode; videoQuality?: VideoQuality; audioQuality?: AudioQuality };
  labels: PasteBarLabels;
}) {
  const clientRef = useRef(client);
  clientRef.current = client;
  const labelsRef = useRef(labels);
  labelsRef.current = labels;
  const draftRef = useRef<HTMLTextAreaElement>(null);
  const [draft, setDraft] = useState("");
  const [focused, setFocused] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [profileStatus, setProfileStatus] = useState<string | null>(null);
  const [profileError, setProfileError] = useState<string | null>(null);
  const [authPrompt, setAuthPrompt] = useState<{ platform: string; url: string } | null>(null);
  // WS-5: "+ Transcript" upgrades an audio/video download to action:"both".
  const [wantsTranscript, setWithTranscript] = useState(false);
  // Download plus transcript in one job is a paid option.
  const withTranscript = pro && wantsTranscript;
  const [mediaMode, setMediaMode] = useState<MediaMode>(defaults?.output ?? "transcribe");
  const [videoQuality, setVideoQuality] = useState<VideoQuality>(defaults?.videoQuality ?? "p1080");
  const [audioQuality, setAudioQuality] = useState<AudioQuality>(defaults?.audioQuality ?? "best");
  useEffect(() => {
    if (defaults?.output) setMediaMode(defaults.output);
  }, [defaults?.output]);
  useEffect(() => {
    if (defaults?.videoQuality) setVideoQuality(defaults.videoQuality);
  }, [defaults?.videoQuality]);
  useEffect(() => {
    if (defaults?.audioQuality) setAudioQuality(defaults.audioQuality);
  }, [defaults?.audioQuality]);
  const source = useMemo(() => mediaKindForInputs(draft), [draft]);
  // Free tier caps video downloads at 1080p — 4K/source stay visible but
  // Pro-marked.
  const effectiveVideoQuality = allowedVideoQuality(videoQuality, pro);
  const linkCount = draft.split(/\r?\n/).filter((line) => line.trim()).length;
  const unavailable = (mode: MediaMode) => {
    if (!draft.trim()) return false;
    // "Save images" needs at least one image-capable line; mixed drafts
    // save images where they can and transcribe the rest (splitImageLines).
    if (mode === "images") return splitImageLines(draft).image.length === 0;
    return (
      mode !== "transcribe" &&
      (source.kind === "local" ||
        (mode === "video" && (source.kind === "audio" || source.kind === "mixed")))
    );
  };
  const modeUnavailable = unavailable(mediaMode);
  const outputSegments = useSegmentedControl({
    value: mediaMode,
    options: MEDIA_MODES.map((value) => ({ value, disabled: unavailable(value) })),
    onChange: setMediaMode,
    label: labels.output,
    disabled: submitBlocked,
  });
  /** Why the chosen mode is unavailable; the host words it. */
  const unavailableReason: "local" | "audio_only" | null = modeUnavailable
    ? source.kind === "local"
      ? "local"
      : "audio_only"
    : null;
  /** Send one profile URL for a batch save. Returns true when the engine
   * accepted it; a needs_auth reply opens the sign-in prompt instead. */
  const sendProfile = useCallback(async (url: string): Promise<boolean> => {
    try {
      const response = await clientRef.current.submitProfileImages(url);
      setAuthPrompt(null);
      setProfileError(null);
      setProfileStatus(labelsRef.current.profileQueued(response.accepted, response.profile));
      return true;
    } catch (error) {
      const message = formatInvokeError(error);
      const platform = needsAuthPlatform(message);
      setProfileStatus(null);
      if (platform) {
        setAuthPrompt({ platform, url });
        setProfileError(null);
      } else {
        setAuthPrompt(null);
        setProfileError(message);
      }
      return false;
    }
  }, []);
  /** #251: send one playlist or channel URL; the engine queues one job per
   * video with the chosen media spec. Returns true when it was accepted. */
  const sendPlaylist = useCallback(async (url: string, media?: MediaSpec): Promise<boolean> => {
    try {
      const response = await clientRef.current.submitPlaylist(url, media);
      setAuthPrompt(null);
      setProfileError(null);
      setProfileStatus(
        labelsRef.current.playlistQueued(response.accepted, response.rejected.length),
      );
      return true;
    } catch (error) {
      setAuthPrompt(null);
      setProfileStatus(null);
      setProfileError(formatInvokeError(error));
      return false;
    }
  }, []);
  const addDraft = useCallback(async () => {
    if (submitBlocked || modeUnavailable || submitting) return;
    const inputText = draftRef.current?.value ?? draft;
    const inputs = inputText
      .split(/\r?\n/)
      .map((value) => value.trim())
      .filter(Boolean);
    if (!inputs.length) return;
    setSubmitting(true);
    try {
      if (mediaMode !== "images" && inputs.length === 1 && isPlaylistUrl(inputs[0])) {
        const playlistSpec = mediaSpecForMode(
          mediaMode,
          effectiveVideoQuality,
          mediaKindForInputs(inputText),
          audioQuality,
          withTranscript,
        );
        if (await sendPlaylist(inputs[0], playlistSpec)) {
          setDraft((current) => (current === inputText ? "" : current));
        }
        return;
      }
      if (mediaMode === "images" && inputs.length === 1 && isProfileUrl(inputs[0])) {
        // #248: a profile link batch-saves its newest posts through the engine.
        if (await sendProfile(inputs[0])) {
          setDraft((current) => (current === inputText ? "" : current));
        }
        return;
      }
      if (mediaMode === "images") {
        // Per line: image-capable links save images; the rest transcribe.
        const { image, other } = splitImageLines(inputText);
        const imageOk = image.length ? await onAdd(image, imageSpecForInputs(image.join("\n"))) : true;
        const otherOk = other.length ? await onAdd(other, undefined) : true;
        if (imageOk && otherOk) {
          setDraft((current) => (current === inputText ? "" : current));
        }
        return;
      }
      const spec = mediaSpecForMode(
        mediaMode,
        effectiveVideoQuality,
        mediaKindForInputs(inputText),
        audioQuality,
        withTranscript,
      );
      if (await onAdd(inputs, spec)) {
        setDraft((current) => (current === inputText ? "" : current));
      }
    } finally {
      setSubmitting(false);
    }
  }, [
    audioQuality,
    draft,
    effectiveVideoQuality,
    mediaMode,
    modeUnavailable,
    onAdd,
    pro,
    sendPlaylist,
    sendProfile,
    submitBlocked,
    submitting,
    withTranscript,
  ]);
  const imageFallback =
    mediaMode === "images" && splitImageLines(draft).other.length > 0;

  /** The add button: queue the draft, or pick files while there is none. */
  const submitOrPick = (pickFiles: () => void) => {
    if (draft.trim()) void addDraft();
    else pickFiles();
  };
  /** Enter queues the draft; Shift + Enter adds a line. */
  const onDraftKeyDown = (event: { key: string; shiftKey: boolean; preventDefault: () => void }) => {
    if (event.key !== "Enter" || event.shiftKey) return;
    event.preventDefault();
    void addDraft();
  };

  /** Open sign-in for the profile the engine refused. */
  const openAuthSignIn = () => {
    if (!authPrompt) return;
    void clientRef.current
      .signIn(authPrompt.platform.toLowerCase(), authPrompt.url)
      .catch((error) => setProfileError(formatInvokeError(error)));
  };
  /** Send that profile again, clearing the draft when it still holds only its URL. */
  const retryAuthProfile = () => {
    if (!authPrompt) return;
    const { url } = authPrompt;
    void sendProfile(url).then((ok) => {
      if (ok) setDraft((current) => (current.trim() === url ? "" : current));
    });
  };

  return {
    draftRef,
    draft,
    setDraft,
    linkCount,
    focused,
    setFocused,
    submitting,
    profileStatus,
    profileError,
    authPrompt,
    withTranscript,
    setWithTranscript,
    mediaMode,
    setMediaMode,
    videoQuality,
    setVideoQuality,
    audioQuality,
    setAudioQuality,
    source,
    effectiveVideoQuality,
    modeUnavailable,
    unavailable,
    unavailableReason,
    outputSegments,
    imageFallback,
    addDraft,
    submitOrPick,
    onDraftKeyDown,
    openAuthSignIn,
    retryAuthProfile,
  };
}
