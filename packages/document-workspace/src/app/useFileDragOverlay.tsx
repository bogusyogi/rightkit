import { useRef, useState, type DragEvent } from "react";

const hasFileDrag = (types: DataTransfer["types"] | null | undefined) => {
  if (!types) return false;
  if (typeof types.includes === "function") return types.includes("Files");
  const domStringList = types as { contains?: (type: string) => boolean };
  return typeof domStringList.contains === "function" && domStringList.contains("Files");
};

/** Root-level file-drag "Drop to open" overlay state + handlers, extracted from App.tsx. */
export function useFileDragOverlay() {
  const [dragOver, setDragOver] = useState(false);
  const dragCounter = useRef(0);
  const rootDragProps = {
    onDragEnter: (e: DragEvent) => {
      if (hasFileDrag(e.dataTransfer?.types)) {
        e.preventDefault();
        dragCounter.current++;
        setDragOver(true);
      }
    },
    onDragOver: (e: DragEvent) => {
      if (hasFileDrag(e.dataTransfer?.types)) {
        e.preventDefault();
        if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
      }
    },
    onDragLeave: (e: DragEvent) => {
      if (dragOver || hasFileDrag(e.dataTransfer?.types)) {
        e.preventDefault();
        dragCounter.current--;
        if (dragCounter.current <= 0) {
          dragCounter.current = 0;
          setDragOver(false);
        }
      }
    },
    onDrop: () => {
      dragCounter.current = 0;
      setDragOver(false);
    },
  };
  return { dragOver, rootDragProps };
}

export function DropOverlay() {
  return (
    <div className="vr-drop-overlay">
      <p className="vr-drop-line">Drop to open</p>
    </div>
  );
}
