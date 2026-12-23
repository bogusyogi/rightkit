import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { decodePng, type DecodedImage } from './visual.js';

export interface ScreenshotEvidenceItem {
  state: string;
  path: string;
  width: number;
  height: number;
  timestamp?: number;
}

export interface ScreenshotEvidenceOptions {
  requiredStates: readonly string[];
  maxAgeMinutes?: number;
  /** Largest allowed excess of dark pixels in the top 8% over the band under it. */
  systemOverlayDarkRatio?: number;
  /** Seconds since the epoch. */
  now?: number;
  cwd?: string;
}

export interface ScreenshotEvidenceReport {
  passes: boolean;
  problems: string[];
}

function darkRatio(image: DecodedImage, top: number, bottom: number, threshold: number): number {
  let dark = 0;
  for (let y = top; y < bottom; y++) {
    for (let x = 0; x < image.width; x++) {
      const at = (y * image.width + x) * 4;
      if (image.data[at] < threshold && image.data[at + 1] < threshold && image.data[at + 2] < threshold) dark++;
    }
  }
  const total = image.width * (bottom - top);
  return total ? dark / total : 0;
}

/**
 * How much darker the top 8% is than the band under it, which usually means a call or
 * Dynamic Island overlay is in the capture. A mostly dark screen (dark theme) reports 0.
 */
export function topOverlayDarkExcess(image: DecodedImage): number {
  if (darkRatio(image, 0, image.height, 55) >= 0.5) return 0;
  const top = Math.max(1, Math.floor(image.height * 0.08));
  const below = Math.min(image.height, top * 2);
  return Math.max(0, darkRatio(image, 0, top, 35) - darkRatio(image, top, below, 35));
}

export function checkScreenshotEvidence(evidence: unknown, options: ScreenshotEvidenceOptions): ScreenshotEvidenceReport {
  const fail = (problem: string): ScreenshotEvidenceReport => ({ passes: false, problems: [problem] });
  const screenshots = (evidence as { screenshots?: unknown } | null)?.screenshots;
  if (!Array.isArray(screenshots)) return fail('screenshot evidence has no screenshots list');
  const limit = options.systemOverlayDarkRatio ?? 0.18;
  const seen = new Set<string>();
  for (const item of screenshots as Partial<ScreenshotEvidenceItem>[]) {
    if (typeof item?.state !== 'string' || typeof item.path !== 'string') return fail(`invalid screenshot evidence item: ${JSON.stringify(item)}`);
    let image: DecodedImage;
    try {
      image = decodePng(readFileSync(resolve(options.cwd ?? process.cwd(), item.path)));
    } catch (error) {
      return fail(`screenshot ${item.path} is missing or not a readable PNG: ${(error as Error).message}`);
    }
    if (image.width !== item.width || image.height !== item.height) return fail(`screenshot dimensions changed for ${item.path}: ${image.width}x${image.height}`);
    const excess = topOverlayDarkExcess(image);
    if (excess > limit) return fail(`possible system overlay in ${item.state}: top dark excess ${excess.toFixed(3)} exceeds ${limit}`);
    seen.add(item.state);
  }
  const missing = options.requiredStates.filter((state) => !seen.has(state));
  if (missing.length) return fail(`missing required screenshot states: ${missing.join(', ')}`);
  if (options.maxAgeMinutes !== undefined) {
    const stamps = (screenshots as ScreenshotEvidenceItem[]).map((item) => item.timestamp).filter((stamp): stamp is number => typeof stamp === 'number');
    if (!stamps.length) return fail('screenshot evidence has no numeric timestamps');
    const age = ((options.now ?? Date.now() / 1000) - Math.max(...stamps)) / 60;
    if (age > options.maxAgeMinutes) return fail(`the newest screenshot is ${age.toFixed(1)} minutes old, older than ${options.maxAgeMinutes}`);
  }
  return { passes: true, problems: [] };
}
