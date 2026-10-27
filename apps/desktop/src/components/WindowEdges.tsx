import type { MouseEvent } from "react";
import { startResize, type ResizeDirection } from "../ipc/window";

// Eight 6 px zones along the undecorated window's edges and corners.
const ZONES: { dir: ResizeDirection; className: string }[] = [
  { dir: "North", className: "top-0 left-1.5 right-1.5 h-1.5 cursor-n-resize" },
  { dir: "South", className: "bottom-0 left-1.5 right-1.5 h-1.5 cursor-s-resize" },
  { dir: "East", className: "right-0 top-1.5 bottom-1.5 w-1.5 cursor-e-resize" },
  { dir: "West", className: "left-0 top-1.5 bottom-1.5 w-1.5 cursor-w-resize" },
  { dir: "NorthEast", className: "top-0 right-0 size-1.5 cursor-ne-resize" },
  { dir: "NorthWest", className: "top-0 left-0 size-1.5 cursor-nw-resize" },
  { dir: "SouthEast", className: "bottom-0 right-0 size-1.5 cursor-se-resize" },
  { dir: "SouthWest", className: "bottom-0 left-0 size-1.5 cursor-sw-resize" },
];

/** The resize edges of the window (`decorations: false` has none of its own). */
export function WindowEdges() {
  const onMouseDown = (dir: ResizeDirection) => (e: MouseEvent) => {
    if (e.button !== 0) return;
    e.preventDefault();
    void startResize(dir).catch(() => undefined);
  };
  return (
    <div aria-hidden="true">
      {ZONES.map((z) => (
        <div key={z.dir} data-resize={z.dir} onMouseDown={onMouseDown(z.dir)} className={`fixed z-[60] ${z.className}`} />
      ))}
    </div>
  );
}
