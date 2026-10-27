import type { ReactNode } from "react";

export function SurfaceCard({ title, children }: { title?: string; children: ReactNode }) {
  return (
    <section className="rounded-surface border border-hairline bg-surface p-5">
      {title ? <h2 className="mb-4 font-serif text-xl font-semibold text-text">{title}</h2> : null}
      {children}
    </section>
  );
}
