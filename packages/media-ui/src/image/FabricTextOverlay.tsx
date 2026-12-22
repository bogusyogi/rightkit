import { useEffect, useRef } from "react";
import { Canvas, Textbox, type FabricObject } from "fabric";
import type { TextLayer } from "./imageEdit.js";
import type { ImageSize } from "./imageViewerState.js";
import { cssFontFamilyForImageText, type ImageFontOptions } from "./imageFonts.js";
import { acquireResource, type MediaAdapters } from "../adapters.js";

interface Props {
  text: TextLayer[];
  selectedId: string | null;
  imageSize: ImageSize;
  interactive: boolean;
  adapters: MediaAdapters;
  onSelect: (id: string | null) => void;
  /** `sameStep` marks a later change of one drag, which belongs to the undo step already recorded. */
  onChange: (id: string, patch: Partial<TextLayer>, sameStep?: boolean) => void;
}

type TextboxWithId = Textbox & { mediaUiId?: string };

export function FabricTextOverlay({
  text,
  selectedId,
  imageSize,
  interactive,
  adapters,
  onSelect,
  onChange,
}: Props) {
  const hostEl = useRef<HTMLDivElement | null>(null);
  const canvasEl = useRef<HTMLCanvasElement | null>(null);
  const fabricCanvas = useRef<Canvas | null>(null);
  const syncing = useRef(false);
  const frame = useRef<number | null>(null);
  const pending = useRef<{ id: string; patch: Partial<TextLayer> } | null>(null);
  const dragRecorded = useRef(false);
  const onSelectRef = useRef(onSelect);
  const onChangeRef = useRef(onChange);
  const fonts = adapters.bundledFonts ?? [];
  const fontOptions = {
    defaultFontId: adapters.defaultFontId,
    fallbackStack: adapters.fallbackFontStack,
    systemFallbackStack: adapters.systemFontFallbackStack,
  };
  const accent = adapters.accentColor ?? "#d9803f";

  useEffect(() => {
    onSelectRef.current = onSelect;
  }, [onSelect]);

  useEffect(() => {
    onChangeRef.current = onChange;
  }, [onChange]);

  useEffect(() => {
    if (!canvasEl.current) return;
    const canvas = new Canvas(canvasEl.current, {
      width: imageSize.width,
      height: imageSize.height,
      backgroundColor: "transparent",
      preserveObjectStacking: true,
      selection: interactive,
    });
    fabricCanvas.current = canvas;
    const releaseCensus = acquireResource(adapters, {
      kind: "fabric-canvas",
      estimatedBytes: imageSize.width * imageSize.height * 4,
    }).release;

    const selectTarget = (target: FabricObject | undefined) => {
      const id = (target as TextboxWithId | undefined)?.mediaUiId ?? null;
      onSelectRef.current(id);
    };
    // Drags commit at most once per frame, using the latest position.
    const flushPending = () => {
      if (frame.current !== null) cancelAnimationFrame(frame.current);
      frame.current = null;
      const next = pending.current;
      pending.current = null;
      if (!next) return;
      onChangeRef.current(next.id, next.patch, dragRecorded.current);
      dragRecorded.current = true;
    };
    const endDrag = () => {
      flushPending();
      dragRecorded.current = false;
    };
    const syncTarget = (target: FabricObject | undefined, commitNow = false) => {
      if (syncing.current) return;
      const object = target as TextboxWithId | undefined;
      if (!object?.mediaUiId) return;
      normalizeScale(object);
      if (pending.current && pending.current.id !== object.mediaUiId) endDrag();
      pending.current = { id: object.mediaUiId, patch: objectToPatch(object, imageSize) };
      if (commitNow) endDrag();
      else if (frame.current === null) frame.current = requestAnimationFrame(flushPending);
    };

    canvas.on("selection:created", (event) => selectTarget(event.selected?.[0]));
    canvas.on("selection:updated", (event) => selectTarget(event.selected?.[0]));
    canvas.on("selection:cleared", () => onSelectRef.current(null));
    canvas.on("object:moving", (event) => syncTarget(event.target));
    canvas.on("object:scaling", (event) => syncTarget(event.target));
    canvas.on("object:rotating", (event) => syncTarget(event.target));
    canvas.on("object:modified", (event) => syncTarget(event.target, true));
    canvas.on("mouse:up", endDrag);
    canvas.on("text:changed", (event) => syncTarget(event.target, true));

    return () => {
      // Commit the last position so a drag cut short by unmount or replacement is not lost.
      endDrag();
      fabricCanvas.current = null;
      releaseCensus();
      void canvas.dispose();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [imageSize.height, imageSize.width, interactive, imageSize]);

  useEffect(() => {
    const canvas = fabricCanvas.current;
    if (!canvas) return;
    canvas.setDimensions({ width: imageSize.width, height: imageSize.height });
  }, [imageSize.height, imageSize.width]);

  useEffect(() => {
    const canvas = fabricCanvas.current;
    if (!canvas) return;
    syncing.current = true;
    const objects = new Map<string, TextboxWithId>();
    for (const object of canvas.getObjects()) {
      const textbox = object as TextboxWithId;
      if (textbox.mediaUiId) objects.set(textbox.mediaUiId, textbox);
    }

    for (const layer of text) {
      const object = objects.get(layer.id);
      if (object && pending.current?.id === layer.id) {
        // Mid-drag the object is ahead of the state; setting it back would lose the newest position.
        objects.delete(layer.id);
      } else if (object) {
        object.set(layerToObject(layer, imageSize, interactive, fonts, accent, fontOptions));
        // Words edited outside the canvas (inspector, undo) must reach the object; leave an in-progress edit alone.
        const words = layer.text || "Text";
        if (!object.isEditing && object.text !== words) object.set({ text: words });
        setTextboxEditingContainer(object, canvas.wrapperEl ?? hostEl.current);
        objects.delete(layer.id);
      } else {
        const textbox = new Textbox(
          layer.text || "Text",
          layerToObject(layer, imageSize, interactive, fonts, accent, fontOptions),
        ) as TextboxWithId;
        textbox.mediaUiId = layer.id;
        setTextboxEditingContainer(textbox, canvas.wrapperEl ?? hostEl.current);
        canvas.add(textbox);
      }
    }
    for (const stale of objects.values()) canvas.remove(stale);
    canvas.getObjects().forEach((object) => {
      object.selectable = interactive;
      object.evented = interactive;
    });
    if (!interactive) canvas.discardActiveObject();
    syncing.current = false;
    canvas.requestRenderAll();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [imageSize, interactive, text, adapters.defaultFontId, adapters.fallbackFontStack, adapters.systemFontFallbackStack]);

  useEffect(() => {
    const canvas = fabricCanvas.current;
    if (!canvas || !interactive) return;
    if (!selectedId) {
      canvas.discardActiveObject();
      canvas.requestRenderAll();
      return;
    }
    const object = canvas
      .getObjects()
      .find((candidate) => (candidate as TextboxWithId).mediaUiId === selectedId);
    if (object && canvas.getActiveObject() !== object) {
      canvas.setActiveObject(object);
      canvas.requestRenderAll();
    }
  }, [interactive, selectedId]);

  return (
    <div
      ref={hostEl}
      className="rk-iv-overlay"
      style={{ pointerEvents: interactive ? "auto" : "none" }}
      onDoubleClick={(event) => event.stopPropagation()}
      onMouseDown={(event) => {
        if (interactive) event.stopPropagation();
      }}
    >
      <canvas ref={canvasEl} width={imageSize.width} height={imageSize.height} />
    </div>
  );
}

function setTextboxEditingContainer(
  object: TextboxWithId,
  container: HTMLElement | null | undefined,
) {
  if (container)
    (object as TextboxWithId & { hiddenTextareaContainer?: HTMLElement }).hiddenTextareaContainer =
      container;
}

function layerToObject(
  layer: TextLayer,
  image: ImageSize,
  interactive: boolean,
  fonts: MediaFontOptionLike[],
  accent: string,
  fontOptions: ImageFontOptions,
) {
  return {
    left: layer.x * image.width,
    top: layer.y * image.height,
    originX: "center" as const,
    originY: "center" as const,
    width: Math.max(32, layer.width),
    fontSize: Math.max(8, layer.size),
    fontFamily: cssFontFamilyForImageText(fonts, layer.fontFamily, fontOptions),
    fontWeight: layer.bold ? "700" : "400",
    fill: layer.color,
    angle: layer.angle,
    textAlign: "center" as const,
    editable: interactive,
    selectable: interactive,
    evented: interactive,
    transparentCorners: false,
    cornerColor: accent,
    cornerStrokeColor: "#0f0f0e",
    borderColor: accent,
    cornerSize: 10,
    padding: 4,
  };
}

type MediaFontOptionLike = import("../adapters.js").MediaFontOption;

function normalizeScale(object: TextboxWithId) {
  const nextWidth = Math.max(32, (object.width || 32) * (object.scaleX || 1));
  const nextSize = Math.max(8, (object.fontSize || 8) * (object.scaleY || 1));
  object.set({ width: nextWidth, fontSize: nextSize, scaleX: 1, scaleY: 1 });
}

function objectToPatch(object: TextboxWithId, image: ImageSize): Partial<TextLayer> {
  return {
    text: object.text || "",
    x: Math.min(1, Math.max(0, (object.left || 0) / image.width)),
    y: Math.min(1, Math.max(0, (object.top || 0) / image.height)),
    width: Math.max(32, object.width || 32),
    size: Math.max(8, object.fontSize || 8),
    color: String(object.fill || "#ffffff"),
    bold: String(object.fontWeight || "400") !== "400",
    angle: object.angle || 0,
  };
}
