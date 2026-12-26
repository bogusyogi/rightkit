import {
  canvasToArrayBuffer,
  mimeForOutputExtension,
  type ImageSaveExtension,
  type ImageSavePayload,
} from "./imageSave.js";
import { fontCssForImageText, type ImageFontOptions } from "./imageFonts.js";
import type { MediaFontOption } from "../adapters.js";

export const MAX_EXPORT_CANVAS_PIXELS = 50_000_000;

export type ImageAdjustments = {
  brightness: number;
  contrast: number;
  saturation: number;
  hue: number;
  grayscale: number;
  sepia: number;
  blur: number;
};

export type CropRect = { x: number; y: number; width: number; height: number };

export type TextLayer = {
  id: string;
  text: string;
  fontFamily?: string;
  x: number;
  y: number;
  width: number;
  size: number;
  color: string;
  bold: boolean;
  angle: number;
};

export type ExportResize =
  | { mode: "original"; value?: number }
  | { mode: "percent"; value: number }
  | { mode: "width"; value: number }
  | { mode: "height"; value: number };

export type ImageEdit = {
  crop: CropRect | null;
  rotation: number;
  flipX: boolean;
  flipY: boolean;
  adjustments: ImageAdjustments;
  text: TextLayer[];
  resize: ExportResize;
};

export const DEFAULT_ADJUSTMENTS: ImageAdjustments = {
  brightness: 100,
  contrast: 100,
  saturation: 100,
  hue: 0,
  grayscale: 0,
  sepia: 0,
  blur: 0,
};

export function initialImageEdit(): ImageEdit {
  return {
    crop: null,
    rotation: 0,
    flipX: false,
    flipY: false,
    adjustments: { ...DEFAULT_ADJUSTMENTS },
    text: [],
    resize: { mode: "original" },
  };
}

export function normalizeEditRotation(rotation: number): number {
  return ((rotation % 360) + 360) % 360;
}

export function hasAdjustmentEdits(adjustments: ImageAdjustments): boolean {
  return (
    adjustments.brightness !== DEFAULT_ADJUSTMENTS.brightness ||
    adjustments.contrast !== DEFAULT_ADJUSTMENTS.contrast ||
    adjustments.saturation !== DEFAULT_ADJUSTMENTS.saturation ||
    adjustments.hue !== DEFAULT_ADJUSTMENTS.hue ||
    adjustments.grayscale !== DEFAULT_ADJUSTMENTS.grayscale ||
    adjustments.sepia !== DEFAULT_ADJUSTMENTS.sepia ||
    adjustments.blur !== DEFAULT_ADJUSTMENTS.blur
  );
}

export function hasImageEdits(edit: ImageEdit): boolean {
  return (
    !!edit.crop ||
    normalizeEditRotation(edit.rotation) !== 0 ||
    edit.flipX ||
    edit.flipY ||
    hasAdjustmentEdits(edit.adjustments) ||
    edit.text.some((t) => t.text.trim())
  );
}

/** Structural equality for edit history; avoids serializing every text layer on each pointer move. */
export function sameImageEdit(a: ImageEdit, b: ImageEdit): boolean {
  return (
    sameCrop(a.crop, b.crop) &&
    a.rotation === b.rotation &&
    a.flipX === b.flipX &&
    a.flipY === b.flipY &&
    sameAdjustments(a.adjustments, b.adjustments) &&
    a.resize.mode === b.resize.mode &&
    a.resize.value === b.resize.value &&
    a.text.length === b.text.length &&
    a.text.every((layer, index) => sameTextLayer(layer, b.text[index]))
  );
}

function sameCrop(a: CropRect | null, b: CropRect | null): boolean {
  return (
    a === b ||
    (!!a && !!b && a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height)
  );
}

function sameAdjustments(a: ImageAdjustments, b: ImageAdjustments): boolean {
  return (
    a.brightness === b.brightness &&
    a.contrast === b.contrast &&
    a.saturation === b.saturation &&
    a.hue === b.hue &&
    a.grayscale === b.grayscale &&
    a.sepia === b.sepia &&
    a.blur === b.blur
  );
}

function sameTextLayer(a: TextLayer, b: TextLayer | undefined): boolean {
  return (
    !!b &&
    a.id === b.id &&
    a.text === b.text &&
    a.fontFamily === b.fontFamily &&
    a.x === b.x &&
    a.y === b.y &&
    a.width === b.width &&
    a.size === b.size &&
    a.color === b.color &&
    a.bold === b.bold &&
    a.angle === b.angle
  );
}

export function cssFilterForAdjustments(adjustments: ImageAdjustments): string {
  const parts = [
    `brightness(${adjustments.brightness}%)`,
    `contrast(${adjustments.contrast}%)`,
    `saturate(${adjustments.saturation}%)`,
    `hue-rotate(${adjustments.hue}deg)`,
    `grayscale(${adjustments.grayscale}%)`,
    `sepia(${adjustments.sepia}%)`,
  ];
  if (adjustments.blur > 0) parts.push(`blur(${adjustments.blur}px)`);
  return parts.join(" ");
}

export function cropSourceSize(
  image: { width: number; height: number },
  crop: CropRect | null,
): { width: number; height: number } {
  return crop ? { width: Math.max(1, crop.width), height: Math.max(1, crop.height) } : image;
}

export function outputScaleForResize(
  source: { width: number; height: number },
  resize: ExportResize,
): number {
  if (source.width <= 0 || source.height <= 0) return 1;
  if (resize.mode === "percent") return clampScale(resize.value / 100);
  if (resize.mode === "width") return clampScale(resize.value / source.width);
  if (resize.mode === "height") return clampScale(resize.value / source.height);
  return 1;
}

export function exportDimensionsFor(
  source: { width: number; height: number },
  resize: ExportResize,
): { width: number; height: number } {
  const scale = outputScaleForResize(source, resize);
  return {
    width: Math.max(1, Math.round(source.width * scale)),
    height: Math.max(1, Math.round(source.height * scale)),
  };
}

export function validateExportCanvasSize(size: { width: number; height: number }) {
  const pixels = size.width * size.height;
  if (!Number.isFinite(pixels) || pixels > MAX_EXPORT_CANVAS_PIXELS) {
    const megapixels = Math.ceil((pixels / 1_000_000) * 10) / 10;
    throw new Error(
      `The edited picture would have ${megapixels.toLocaleString()} million pixels. The most that can be saved is ${(MAX_EXPORT_CANVAS_PIXELS / 1_000_000).toLocaleString()} million.`,
    );
  }
}

function clampScale(scale: number): number {
  if (!Number.isFinite(scale)) return 1;
  return Math.min(8, Math.max(0.01, scale));
}

/**
 * Re-express a recipe authored against a display-sized image in the pixel
 * space of the original it will be rendered from. Crop rectangles and text
 * size/width are stored in display pixels (text x/y are normalized); applying
 * them to a larger original unscaled crops the wrong region and shrinks text.
 */
export function scaleEditToSource(
  edit: ImageEdit,
  editSpace: { width: number; height: number } | null | undefined,
  source: { width: number; height: number },
): ImageEdit {
  if (!editSpace || editSpace.width <= 0 || editSpace.height <= 0) return edit;
  if (editSpace.width === source.width && editSpace.height === source.height) return edit;
  const sx = source.width / editSpace.width;
  const sy = source.height / editSpace.height;
  const crop = edit.crop
    ? clampToImage(
        {
          x: edit.crop.x * sx,
          y: edit.crop.y * sy,
          width: edit.crop.width * sx,
          height: edit.crop.height * sy,
        },
        source,
      )
    : null;
  return {
    ...edit,
    crop,
    text: edit.text.map((layer) => ({
      ...layer,
      size: layer.size * sx,
      width: layer.width * sx,
    })),
  };
}

function clampToImage(crop: CropRect, image: { width: number; height: number }): CropRect {
  const width = Math.min(image.width, Math.max(1, Math.round(crop.width)));
  const height = Math.min(image.height, Math.max(1, Math.round(crop.height)));
  return {
    x: Math.min(image.width - width, Math.max(0, Math.round(crop.x))),
    y: Math.min(image.height - height, Math.max(0, Math.round(crop.y))),
    width,
    height,
  };
}

function loadImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const image = new Image();
    // Without this, the canvas below gets tainted on ANY cross-origin load regardless of the
    // server's Access-Control-Allow-Origin header — that header only takes effect if the element
    // actually requests CORS mode. A tainted canvas throws a SecurityError on the toBlob()/
    // toDataURL() read-back this export always needs.
    image.crossOrigin = "anonymous";
    image.onload = () => resolve(image);
    image.onerror = () => reject(new Error("could not load image for export"));
    image.src = src;
  });
}

function rotatedCanvasSize(
  width: number,
  height: number,
  rotation: number,
): { width: number; height: number } {
  const normalized = normalizeEditRotation(rotation);
  return normalized === 90 || normalized === 270
    ? { width: height, height: width }
    : { width, height };
}

/**
 * Render the edit recipe (crop → rotate/flip → filters → text layers → resize)
 * to a canvas and return encoded image bytes. The app decides where they go
 * (`saveImage` adapter or its own write path).
 */
export async function exportImageEdit(
  source: string,
  edit: ImageEdit,
  outputExt: ImageSaveExtension,
  fonts: MediaFontOption[] = [],
  /** Pixel size of the image the recipe was authored against (the display variant). */
  editSpace?: { width: number; height: number } | null,
  /** Default font id and fallback stack, so export matches the on-screen text. */
  fontOptions: ImageFontOptions = {},
): Promise<ImageSavePayload> {
  const image = await loadImage(source);
  edit = scaleEditToSource(
    edit,
    editSpace,
    { width: image.naturalWidth || image.width, height: image.naturalHeight || image.height },
  );
  const crop = edit.crop ?? {
    x: 0,
    y: 0,
    width: image.naturalWidth || image.width,
    height: image.naturalHeight || image.height,
  };
  const cropped = cropSourceSize(
    { width: image.naturalWidth || image.width, height: image.naturalHeight || image.height },
    crop,
  );
  const rotated = rotatedCanvasSize(cropped.width, cropped.height, edit.rotation);
  const output = exportDimensionsFor(rotated, edit.resize);
  validateExportCanvasSize(output);
  const scale = output.width / rotated.width;
  const canvas = document.createElement("canvas");
  canvas.width = output.width;
  canvas.height = output.height;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("could not create image export canvas");
  await ensureTextFontsReady(edit.text, fonts, fontOptions);

  const needsPixelFallback = hasAdjustmentEdits(edit.adjustments) && !canvasFilterSupported();
  ctx.save();
  if (!needsPixelFallback) {
    ctx.filter = cssFilterForAdjustments(edit.adjustments);
  }
  ctx.translate(output.width / 2, output.height / 2);
  ctx.rotate((normalizeEditRotation(edit.rotation) * Math.PI) / 180);
  ctx.scale(edit.flipX ? -scale : scale, edit.flipY ? -scale : scale);
  ctx.drawImage(
    image,
    crop.x,
    crop.y,
    crop.width,
    crop.height,
    -crop.width / 2,
    -crop.height / 2,
    crop.width,
    crop.height,
  );
  if (needsPixelFallback) {
    ctx.save();
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    const imgData = ctx.getImageData(0, 0, output.width, output.height);
    applyAdjustmentsToImageData(imgData.data, output.width, output.height, edit.adjustments);
    ctx.putImageData(imgData, 0, 0);
    ctx.restore();
  }
  for (const layer of edit.text) {
    const text = layer.text.trim();
    if (!text) continue;
    const sourceX = layer.x * (image.naturalWidth || image.width) - crop.x - crop.width / 2;
    const sourceY = layer.y * (image.naturalHeight || image.height) - crop.y - crop.height / 2;
    ctx.save();
    ctx.filter = "none";
    const fontSize = Math.max(8, layer.size);
    const font = fontCssForImageText(fonts, layer.fontFamily, fontSize, layer.bold, fontOptions);
    const lines = wrapText(
      ctx,
      text,
      Math.max(fontSize, layer.width || fontSize * text.length),
      font,
    );
    ctx.translate(sourceX, sourceY);
    ctx.rotate(((layer.angle || 0) * Math.PI) / 180);
    ctx.fillStyle = layer.color;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.font = font;
    ctx.lineWidth = Math.max(2, fontSize * 0.08);
    ctx.strokeStyle = "rgba(0,0,0,0.38)";
    const lineHeight = fontSize * 1.16;
    const firstY = -((lines.length - 1) * lineHeight) / 2;
    lines.forEach((line, index) => {
      const y = firstY + index * lineHeight;
      ctx.strokeText(line, 0, y);
      ctx.fillText(line, 0, y);
    });
    ctx.restore();
  }
  ctx.restore();

  const mime = mimeForOutputExtension(outputExt);
  return { buffer: await canvasToArrayBuffer(canvas, mime), extension: outputExt, mime };
}

async function ensureTextFontsReady(
  text: TextLayer[],
  fonts: MediaFontOption[],
  fontOptions: ImageFontOptions,
): Promise<void> {
  const fontSet = document.fonts;
  if (!fontSet?.load) return;
  await Promise.all(
    text
      .filter((layer) => layer.text.trim())
      .map((layer) =>
        fontSet
          .load(fontCssForImageText(fonts, layer.fontFamily, layer.size, layer.bold, fontOptions))
          .catch(() => undefined),
      ),
  );
}

function wrapText(
  ctx: CanvasRenderingContext2D,
  text: string,
  maxWidth: number,
  font: string,
): string[] {
  ctx.font = font;
  const words = text.split(/\s+/);
  const lines: string[] = [];
  let line = "";
  for (const word of words) {
    const next = line ? `${line} ${word}` : word;
    if (line && ctx.measureText(next).width > maxWidth) {
      lines.push(line);
      line = word;
    } else {
      line = next;
    }
  }
  if (line) lines.push(line);
  return lines.length ? lines : [text];
}

let cachedCanvasFilterSupported: boolean | null = null;

function canvasFilterSupported(): boolean {
  if (cachedCanvasFilterSupported !== null) return cachedCanvasFilterSupported;
  try {
    const c = document.createElement("canvas");
    c.width = 1;
    c.height = 1;
    const g = c.getContext("2d");
    if (!g || !("filter" in g)) {
      cachedCanvasFilterSupported = false;
      return false;
    }
    g.filter = "brightness(200%)";
    g.fillStyle = "rgb(64, 64, 64)";
    g.fillRect(0, 0, 1, 1);
    const pixel = g.getImageData(0, 0, 1, 1).data;
    cachedCanvasFilterSupported = (pixel[0] ?? 0) > 100;
    return cachedCanvasFilterSupported;
  } catch {
    cachedCanvasFilterSupported = false;
    return false;
  }
}

function clampByte(v: number): number {
  return v <= 0 ? 0 : v >= 255 ? 255 : v;
}

function clampUnit(v: number): number {
  return v <= 0 ? 0 : v >= 1 ? 1 : v;
}

/**
 * Software fallback for CSS Filter Effects Level 1 adjustments on WebViews where
 * `CanvasRenderingContext2D.filter` is unsupported or ignored (e.g. macOS WKWebView).
 */
export function applyAdjustmentsToImageData(
  data: Uint8ClampedArray,
  width: number,
  height: number,
  adjustments: ImageAdjustments,
): void {
  const bright = Math.max(0, adjustments.brightness) / 100;
  const contrast = Math.max(0, adjustments.contrast) / 100;
  const sat = Math.max(0, adjustments.saturation) / 100;
  const hueRad = (adjustments.hue * Math.PI) / 180;
  const hueCos = Math.cos(hueRad);
  const hueSin = Math.sin(hueRad);
  const gray = clampUnit(adjustments.grayscale / 100);
  const sepia = clampUnit(adjustments.sepia / 100);

  const doBright = adjustments.brightness !== 100;
  const doContrast = adjustments.contrast !== 100;
  const doSat = adjustments.saturation !== 100;
  const doHue = adjustments.hue % 360 !== 0;
  const doGray = gray > 0;
  const doSepia = sepia > 0;

  if (doBright || doContrast || doSat || doHue || doGray || doSepia) {
    for (let i = 0; i < data.length; i += 4) {
      let r = data[i] ?? 0;
      let g = data[i + 1] ?? 0;
      let b = data[i + 2] ?? 0;

      if (doBright) {
        r = clampByte(r * bright);
        g = clampByte(g * bright);
        b = clampByte(b * bright);
      }
      if (doContrast) {
        r = clampByte((r - 127.5) * contrast + 127.5);
        g = clampByte((g - 127.5) * contrast + 127.5);
        b = clampByte((b - 127.5) * contrast + 127.5);
      }
      if (doSat) {
        const nr = (0.213 + 0.787 * sat) * r + (0.715 - 0.715 * sat) * g + (0.072 - 0.072 * sat) * b;
        const ng = (0.213 - 0.213 * sat) * r + (0.715 + 0.285 * sat) * g + (0.072 - 0.072 * sat) * b;
        const nb = (0.213 - 0.213 * sat) * r + (0.715 - 0.715 * sat) * g + (0.072 + 0.928 * sat) * b;
        r = clampByte(nr);
        g = clampByte(ng);
        b = clampByte(nb);
      }
      if (doHue) {
        const nr =
          (0.213 + hueCos * 0.787 - hueSin * 0.213) * r +
          (0.715 - hueCos * 0.715 - hueSin * 0.715) * g +
          (0.072 - hueCos * 0.072 + hueSin * 0.928) * b;
        const ng =
          (0.213 - hueCos * 0.213 + hueSin * 0.143) * r +
          (0.715 + hueCos * 0.285 + hueSin * 0.14) * g +
          (0.072 - hueCos * 0.072 - hueSin * 0.283) * b;
        const nb =
          (0.213 - hueCos * 0.213 - hueSin * 0.787) * r +
          (0.715 - hueCos * 0.715 + hueSin * 0.715) * g +
          (0.072 + hueCos * 0.928 + hueSin * 0.072) * b;
        r = clampByte(nr);
        g = clampByte(ng);
        b = clampByte(nb);
      }
      if (doGray) {
        const u = 1 - gray;
        const nr = (0.2126 + 0.7874 * u) * r + (0.7152 - 0.7152 * u) * g + (0.0722 - 0.0722 * u) * b;
        const ng = (0.2126 - 0.2126 * u) * r + (0.7152 + 0.2848 * u) * g + (0.0722 - 0.0722 * u) * b;
        const nb = (0.2126 - 0.2126 * u) * r + (0.7152 - 0.7152 * u) * g + (0.0722 + 0.9278 * u) * b;
        r = clampByte(nr);
        g = clampByte(ng);
        b = clampByte(nb);
      }
      if (doSepia) {
        const u = 1 - sepia;
        const nr = (0.393 + 0.607 * u) * r + (0.769 - 0.769 * u) * g + (0.189 - 0.189 * u) * b;
        const ng = (0.349 - 0.349 * u) * r + (0.686 + 0.314 * u) * g + (0.168 - 0.168 * u) * b;
        const nb = (0.272 - 0.272 * u) * r + (0.534 - 0.534 * u) * g + (0.131 + 0.869 * u) * b;
        r = clampByte(nr);
        g = clampByte(ng);
        b = clampByte(nb);
      }

      data[i] = Math.round(r);
      data[i + 1] = Math.round(g);
      data[i + 2] = Math.round(b);
    }
  }

  if (adjustments.blur > 0 && width > 1 && height > 1) {
    boxBlurRgba(data, width, height, Math.max(1, Math.round(adjustments.blur)));
  }
}

function boxBlurRgba(data: Uint8ClampedArray, width: number, height: number, radius: number): void {
  const tmp = new Uint8ClampedArray(data.length);
  const win = radius * 2 + 1;
  for (let pass = 0; pass < 2; pass++) {
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        let sr = 0;
        let sg = 0;
        let sb = 0;
        let sa = 0;
        for (let dx = -radius; dx <= radius; dx++) {
          const sx = x + dx < 0 ? 0 : x + dx >= width ? width - 1 : x + dx;
          const idx = (y * width + sx) * 4;
          sr += data[idx] ?? 0;
          sg += data[idx + 1] ?? 0;
          sb += data[idx + 2] ?? 0;
          sa += data[idx + 3] ?? 0;
        }
        const out = (y * width + x) * 4;
        tmp[out] = Math.round(sr / win);
        tmp[out + 1] = Math.round(sg / win);
        tmp[out + 2] = Math.round(sb / win);
        tmp[out + 3] = Math.round(sa / win);
      }
    }
    for (let x = 0; x < width; x++) {
      for (let y = 0; y < height; y++) {
        let sr = 0;
        let sg = 0;
        let sb = 0;
        let sa = 0;
        for (let dy = -radius; dy <= radius; dy++) {
          const sy = y + dy < 0 ? 0 : y + dy >= height ? height - 1 : y + dy;
          const idx = (sy * width + x) * 4;
          sr += tmp[idx] ?? 0;
          sg += tmp[idx + 1] ?? 0;
          sb += tmp[idx + 2] ?? 0;
          sa += tmp[idx + 3] ?? 0;
        }
        const out = (y * width + x) * 4;
        data[out] = Math.round(sr / win);
        data[out + 1] = Math.round(sg / win);
        data[out + 2] = Math.round(sb / win);
        data[out + 3] = Math.round(sa / win);
      }
    }
  }
}
