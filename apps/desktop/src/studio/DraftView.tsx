import { useEffect, useState, type CSSProperties } from "react";
import { useMediaQuery } from "../hooks/useMediaQuery";
import { getClientSections } from "../ipc/commands";
import type { GroupKind, SectionView } from "../ipc/types";
import { useCommand } from "../notices/NoticeHost";

/**
 * The Client view: the draft's sections as headings and bullets, React text
 * nodes only (model text is never parsed as HTML or Markdown). `reveal` plays
 * the draft reveal (sections 40 ms apart); under reduced motion it is a fade.
 */
export function DraftView({
  draftId,
  group,
  version,
  reveal,
}: {
  draftId: number;
  group: GroupKind;
  /** Bumped after an edit is saved, to reload. */
  version: number;
  reveal: boolean;
}) {
  const command = useCommand();
  const reduced = useMediaQuery("(prefers-reduced-motion: reduce)");
  const [sections, setSections] = useState<SectionView[] | null>(null);

  useEffect(() => {
    let active = true;
    void command(getClientSections(draftId, group)).then((s) => {
      if (active && s) setSections(s);
    });
    return () => {
      active = false;
    };
  }, [command, draftId, group, version]);

  if (!sections) return null;
  return (
    <div className="flex flex-col gap-5">
      {sections.map((s, i) => {
        const motion = reveal ? (reduced ? "wl-fade" : "wl-reveal") : "";
        const style = reveal && !reduced ? ({ "--wl-stagger": String(i) } as CSSProperties) : undefined;
        return (
          <div key={`${group}-${i}`} className={`flex flex-col gap-2 ${motion}`} style={style}>
            <h3 className="font-serif text-lg font-semibold text-text">{s.heading}</h3>
            <ul className="flex list-disc flex-col gap-1 pl-5 text-sm text-text">
              {s.bullets.map((b, j) => (
                <li key={j} className="break-words">
                  {b}
                </li>
              ))}
            </ul>
          </div>
        );
      })}
    </div>
  );
}
