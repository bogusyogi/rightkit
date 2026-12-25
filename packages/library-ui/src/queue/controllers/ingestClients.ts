// The queue's clients over the commands of `rightkit-ingest-tauri`. The host supplies its file dialogs
// and the words in them.
import type { MediaAdapters } from "@rightkit/media-ui";
import { convertFileSrc } from "@tauri-apps/api/core";
import type {
  DisplayJob,
  DoctorReport,
  JobEvent,
  ProfileImagesResponse,
  TranscriptDetail,
  TranscriptVariant,
} from "../contract.js";
import { MEDIA_IMAGE_PDF_EXTENSIONS } from "../lib/fileFilters.js";
import type { HistoryPage } from "../lib/historyPage.js";
import { getCurrentWebview, invoke as tauriInvoke, listen as tauriListen } from "../lib/ipc/index.js";
import { hasUrlScheme } from "../lib/libraryDetail.js";
import type { PlaylistResponse } from "../lib/playlistUrl.js";
import { TRANSCRIPT_FILE_COMMANDS } from "../lib/transcriptActions.js";
import type { InvokeFn } from "../lib/transcriptLoad.js";
import type { QueueClient } from "./queueClient.js";
import type { JobSignInClient } from "./useJobSignIn.js";
import type { PasteBarClient } from "./usePasteBarController.js";
import type { TranscriptDetailClient } from "./useTranscriptDetailController.js";
import type { WorkspaceClient } from "./useWorkspaceController.js";

/** Command names of the settings page, for `useSettingsController`. */
export const INGEST_SETTINGS_COMMANDS = {
  settingsSnapshot: "get_settings_snapshot",
  setSettings: "set_settings",
  authStatus: "auth_status",
  runtimeStatus: "whisper_runtime_status",
  syncStatus: "cloud_sync_status",
  syncGrantConsent: "cloud_sync_grant_consent",
  setSyncEnabled: "set_cloud_sync_enabled",
  syncNow: "cloud_sync_now",
  bridgeStatus: "pro_bridge_status",
  bridgeSetKeychainSync: "pro_bridge_set_keychain_sync_enabled",
  bridgeSetProResolution: "pro_bridge_set_pro_resolution_enabled",
} as const;

/** The error code of a settings write that lost to another writer. */
export const INGEST_SETTINGS_CONFLICT = "settings_conflict";

/** Command names of the actions on a signed-in source. */
export const INGEST_AUTH_COMMANDS = { signIn: "sign_in", test: "test_auth", clear: "clear_auth" } as const;

/** Command names of the native update check and install, for `createNativeUpdateCheck`. */
export const INGEST_UPDATE_COMMANDS = {
  checkCommand: "update_native_check",
  installCommand: "update_native_install",
} as const;

/** The shell's text fetch from the app's own site, for `createTextRequestFetch`. */
export const INGEST_REQUEST_COMMAND = "brand_request";

export interface IngestClientOptions {
  /** The host's native file picker. */
  pickFiles: (options: {
    filters: { name: string; extensions: string[] }[];
  }) => Promise<string[] | null | undefined>;
  /** The host's save dialog. */
  pickSavePath: TranscriptDetailClient["pickSavePath"];
  /** Name of the accepted file types in the file picker. */
  fileTypeName: string;
  /** Rows per history page. */
  historyPageSize: number;
  /** Default: Tauri's own. */
  invoke?: InvokeFn;
  listen?: (event: string, handler: (event: { payload: JobEvent }) => void) => Promise<() => void>;
  fileUrl?: (path: string) => string;
}

export interface IngestClients {
  queue: QueueClient;
  workspace: WorkspaceClient;
  pasteBar: PasteBarClient;
  signIn: JobSignInClient;
  detail: TranscriptDetailClient;
  media: Required<Pick<MediaAdapters, "resolveSrc" | "preparePlayback" | "cancelPlayback" | "setFullscreen">>;
  doctor: () => Promise<DoctorReport>;
  /** Records that the first-run steps are finished, or were skipped. */
  completeOnboarding: (skipped: boolean) => Promise<void>;
}

export function createIngestClients(options: IngestClientOptions): IngestClients {
  const { pickFiles, pickSavePath, fileTypeName, historyPageSize } = options;
  const invoke: InvokeFn = options.invoke ?? tauriInvoke;
  const listen = options.listen ?? ((event, handler) => tauriListen<JobEvent>(event, handler));
  const fileUrl = options.fileUrl ?? ((path) => convertFileSrc(path));
  const signIn = (platform: string, url: string) => invoke(INGEST_AUTH_COMMANDS.signIn, { platform, url });

  return {
    queue: {
      getJobs: () => invoke<DisplayJob[]>("get_jobs"),
      addJobs: (inputs, media) => invoke<DisplayJob[]>("add_jobs", { inputs, media }),
      addPastedImage: (b64, ext) => invoke<DisplayJob[]>("add_pasted_image", { b64, ext }),
      transcribeSavedMedia: (id) => invoke<DisplayJob>("transcribe_saved_media", { id }),
      removeJob: (id) => invoke("remove_job", { id }),
      cancelJob: (id) => invoke("cancel_job", { id }),
      completeSignIn: (platform) => invoke("complete_sign_in", { platform }),
      releaseAuthBrowser: (platform) => invoke("release_auth_browser", { platform }),
      pickFiles: () => pickFiles({ filters: [{ name: fileTypeName, extensions: MEDIA_IMAGE_PDF_EXTENSIONS }] }),
      onDragDrop: (listener) => getCurrentWebview().onDragDropEvent(listener),
    },
    workspace: {
      getHistoryPage: (cursor) =>
        invoke<HistoryPage>("get_history_page", { query: "", cursor, limit: historyPageSize }),
    },
    pasteBar: {
      submitProfileImages: (url) => invoke<ProfileImagesResponse>("submit_profile_images", { url }),
      submitPlaylist: (url, media) => invoke<PlaylistResponse>("submit_playlist", { url, media }),
      signIn,
    },
    signIn: {
      signIn,
      importAuthCookies: (platform, cookiesText) => invoke("import_auth_cookies", { platform, cookiesText }),
      importAuthFromBrowser: (platform, browser) => invoke("import_auth_from_browser", { platform, browser }),
      openAuthUrlInBrowser: (platform, browser, url) =>
        invoke("open_auth_url_in_browser", { platform, browser, url }),
    },
    detail: {
      getTranscript: (id) => invoke<TranscriptDetail>("get_transcript", { id }),
      getVariant: (id, kind) => invoke<TranscriptVariant>("get_transcript_variant", { id, kind }),
      onJobUpdate: (listener) => listen("job://update", (event) => listener(event.payload)),
      fileAction: (action, id) => invoke(TRANSCRIPT_FILE_COMMANDS[action], { id }),
      pickSavePath,
      // The engine writes the recorded body and checks the plan; the page only names the format.
      saveTranscriptAs: (id, dest, format) => invoke("save_transcript_as", { id, dest, format }),
    },
    media: {
      resolveSrc: (source) => (hasUrlScheme(source) ? source : fileUrl(source)),
      // By record id: the page never names a file to convert.
      preparePlayback: ({ id, requestId }) => invoke<string>("prepare_media_playback", { id, requestId }),
      cancelPlayback: (requestId) => invoke<void>("cancel_media_playback", { requestId }),
      setFullscreen: (on) => invoke<void>("rk_shell_set_fullscreen", { on }),
    },
    doctor: () => invoke<DoctorReport>("doctor"),
    completeOnboarding: (skipped) => invoke<void>("onboarding_complete", { skipped }),
  };
}
