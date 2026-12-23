// Getting files into a view: a hidden file input the view opens, and a drop zone over the view's area. Both hand the
// files to `take`. No markup or wording.
import { useRef, useState, type ChangeEvent, type DragEvent, type RefObject } from "react";

/** A file input the view opens with `open`. Picks go to `take`; the input is cleared after each pick so the same file can be picked again. */
export function useFilePicker(take: (files: FileList) => void): {
  ref: RefObject<HTMLInputElement | null>;
  open: () => void;
  onChange: (e: ChangeEvent<HTMLInputElement>) => void;
} {
  const ref = useRef<HTMLInputElement>(null);
  return {
    ref,
    open: () => ref.current?.click(),
    onChange: (e) => {
      const input = e.target;
      const files = input.files;
      if (files && files.length) take(files);
      input.value = "";
    },
  };
}

/** A drop zone: `dragOver` is true while files are dragged over it. Dropped files go to `take`. */
export function useFileDrop(take: (files: FileList) => void): {
  dragOver: boolean;
  dropProps: {
    onDragOver: (e: DragEvent<Element>) => void;
    onDragLeave: (e: DragEvent<Element>) => void;
    onDrop: (e: DragEvent<Element>) => void;
  };
} {
  const [dragOver, setDragOver] = useState(false);
  return {
    dragOver,
    dropProps: {
      onDragOver: (e) => {
        e.preventDefault();
        if (!dragOver) setDragOver(true);
      },
      onDragLeave: (e) => {
        if (e.currentTarget === e.target) setDragOver(false);
      },
      onDrop: (e) => {
        e.preventDefault();
        setDragOver(false);
        if (e.dataTransfer.files?.length) take(e.dataTransfer.files);
      },
    },
  };
}
