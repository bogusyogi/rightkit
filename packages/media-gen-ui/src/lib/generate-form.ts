// Rules behind the Generate form: which step a Run takes, what a prompt must say, the request and
// input URLs a run sends, and the voice fallback. Kept free of React and the engine bridge so node
// tests load it directly. Imports are type-only, plus the pure model picker.

import type { GenerateRequest, MediaKind, ModelEntry } from './api.js';
import { noModelMessage, pickOtherProviderModel } from './model-select.js';

/** Local image sizes per aspect; other aspects use the local profile's own defaults. */
export const LOCAL_SIZE: Record<string, [number, number]> = {
  '1:1': [1024, 1024],
  '16:9': [1344, 768],
  '9:16': [768, 1344],
  '4:3': [1152, 864]
};

/** The voice fallback offers another route than the ElevenLabs voice that refused the job (voice_unavailable). */
export const VOICE_FALLBACK_AWAY_FROM = 'elevenlabs';

/** Kinds driven by their input URLs, not by the prompt text. */
export function isMediaKind(kind: MediaKind): boolean {
  return kind === 'music' || kind === 'sfx' || kind === 'upscale' || kind === 'lipsync';
}

/** Name of a model in a job title: the label without a trailing parenthesised note. */
export function displayName(name: string): string {
  return name.replace(/\s*\([^()]*\)\s*$/, '').trim() || name;
}

/**
 * Why a Run cannot start yet, or null. The engine requires a non-empty prompt on every request,
 * except the input-driven kinds and an avatar driven by its audio.
 */
export function promptProblem(input: { kind: MediaKind; prompt: string; audioUrl: string }): string | null {
  const text = input.prompt.trim();
  if (text || isMediaKind(input.kind) || (input.kind === 'avatar' && input.audioUrl.trim())) return null;
  return input.kind === 'voice' ? 'Type the script to speak first.' : 'Describe what to generate first.';
}

export type GenerateRunStep ='install' | 'chat' | 'settings' | 'submit-local' | 'submit-cloud';

/** The step a Run takes, in order: install a local model, hand off to the local chat, ask for a key, then submit. */
export function runStep(s: {
  source: 'local' | 'cloud';
  needsInstall: boolean;
  hasProfile: boolean;
  localChatMode: boolean;
  keyReady: boolean;
}): GenerateRunStep {
  if (s.needsInstall && s.hasProfile) return 'install';
  if (s.localChatMode) return 'chat';
  if (!s.keyReady) return 'settings';
  return s.source === 'local' && s.hasProfile ? 'submit-local' : 'submit-cloud';
}

/** Width and height for a local image run. */
export function localImageSize(aspect: string, defaults: { width: number; height: number }): [number, number] {
  return LOCAL_SIZE[aspect] ?? [defaults.width, defaults.height];
}

/** The cloud request a Run sends. An empty prompt is sent as the kind name, as the engine expects. */
export function cloudRequest(input: {
  kind: MediaKind;
  provider: string;
  model: string;
  prompt: string;
  params: Record<string, unknown>;
}): GenerateRequest {
  const text = input.prompt.trim();
  return { kind: input.kind, provider: input.provider, model: input.model, prompt: text || input.kind, params: input.params };
}

/** The input URLs an upscale or lipsync job was started from, kept beside the job; null for other kinds. */
export function jobInputsFor(kind: MediaKind, urls: { imageUrl: string; videoUrl: string; audioUrl: string }): string[] | null {
  if (kind === 'upscale') return [urls.imageUrl.trim()].filter(Boolean);
  if (kind === 'lipsync') return [urls.videoUrl.trim(), urls.audioUrl.trim()].filter(Boolean);
  return null;
}

/** Runs sent from inputs that stay in the form, each with the prompt typed for it and its job. */
const sentRuns: Array<{ inputs: string; prompt: string; jobId: string }> = [];
const runInputs = (r: GenerateRequest) => JSON.stringify([r.kind, r.provider, r.model, r.params]);

/**
 * The jobs of earlier Runs this one repeats, newest last: a Run that needs no typed prompt keeps its
 * inputs, so a second click sends them again. A changed input or a newly typed prompt is a different
 * Run; for music and sound, made from the prompt, so is any typed prompt.
 */
export function earlierRuns(request: GenerateRequest, typed: { prompt: string; audioUrl: string }): string[] {
  if (promptProblem({ kind: request.kind, prompt: '', audioUrl: typed.audioUrl })) return [];
  const inputs = runInputs(request);
  const text = typed.prompt.trim();
  const fromPrompt = request.kind === 'music' || request.kind === 'sfx';
  return sentRuns.filter((s) => s.inputs === inputs && (!text || (!fromPrompt && text === s.prompt))).map((s) => s.jobId);
}

/** Records a submitted Run for `earlierRuns`. */
export function rememberRun(request: GenerateRequest, prompt: string, jobId: string): void {
  sentRuns.push({ inputs: runInputs(request), prompt: prompt.trim(), jobId });
}

/**
 * The voice fallback request: the first other voice route the engine lists, in its list order.
 * `ok: false` carries the line to show when the engine lists no other voice route.
 */
export function voiceFallback(
  models: readonly ModelEntry[],
  text: string
): { ok: true; request: GenerateRequest; label: string } | { ok: false; message: string } {
  const voice = pickOtherProviderModel(models, { kind: 'voice', excludeProvider: VOICE_FALLBACK_AWAY_FROM });
  if (!voice) return { ok: false, message: noModelMessage('voice') };
  return {
    ok: true,
    request: { kind: 'voice', provider: voice.provider, model: voice.model, prompt: text, params: {} },
    label: displayName(voice.label)
  };
}

/** Short error text for a failed submit: the engine's `code: ` prefix is dropped. */
export function submitErrorText(message: string): string {
  return message.replace(/^[a-z][a-z0-9_]*:\s*/, '');
}
