import { describe, expect, it } from "vitest";
import pairs from "./theme.pairs.json";
import css from "./theme.css?raw";

function prop(name: string): string | undefined {
  const m = css.match(new RegExp(`${name}\\s*:\\s*([^;]+);`));
  return m?.[1]?.trim();
}

// Exact token values as RGB triples (so no hex literal lives outside theme.css).
const COLORS: Record<string, [number, number, number]> = {
  canvas: [255, 250, 241],
  surface: [255, 255, 255],
  hairline: [240, 230, 216],
  text: [35, 31, 32],
  muted: [118, 110, 101],
  placeholder: [163, 155, 145],
  accent: [235, 98, 0],
  "accent-ink": [194, 79, 0],
  sage: [42, 157, 143],
  "sage-ink": [31, 122, 111],
  marigold: [244, 162, 97],
  "marigold-surface": [253, 240, 227],
  coral: [217, 83, 79],
  "coral-ink": [179, 54, 47],
  "coral-surface": [251, 227, 226],
};

function rgbOf(hex: string): [number, number, number] {
  const m = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(hex);
  if (!m) return [-1, -1, -1];
  return [parseInt(m[1]!, 16), parseInt(m[2]!, 16), parseInt(m[3]!, 16)];
}

function channel(c: number): number {
  const s = c / 255;
  return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
}
function luminance(hex: string): number {
  const n = parseInt(hex.slice(1), 16);
  return 0.2126 * channel((n >> 16) & 255) + 0.7152 * channel((n >> 8) & 255) + 0.0722 * channel(n & 255);
}
export function ratio(a: string, b: string): number {
  const [la, lb] = [luminance(a), luminance(b)];
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}
function colour(token: string): string {
  const v = prop(`--color-${token}`);
  if (!v) throw new Error(`token ${token} missing from theme.css`);
  return v;
}

describe("theme tokens", () => {
  it.each(Object.entries(COLORS))("--color-%s is rgb %j", (name, rgb) => {
    expect(rgbOf(prop(`--color-${name}`) ?? "")).toEqual(rgb);
  });

  it("declares radii, fonts and the float shadow", () => {
    expect(prop("--radius-surface")).toBe("16px");
    expect(prop("--radius-input")).toBe("12px");
    expect(prop("--font-serif")).toContain("Playfair Display");
    expect(prop("--font-sans")).toContain("Plus Jakarta Sans");
    expect(prop("--font-mono")).toContain("JetBrains Mono");
    expect(prop("--shadow-float")).toMatch(/^0 1px 2px \w+\(35, 31, 32, 0\.06\)$/);
  });

  it("declares the utility classes and a reduced-motion block", () => {
    for (const c of [".wl-focus", ".wl-breathe", ".wl-reveal", ".wl-toast-in", ".wl-fade"]) {
      expect(css).toContain(c);
    }
    expect(css).toContain("@keyframes wl-breathe");
    expect(css).toMatch(/@media \(prefers-reduced-motion: reduce\)/);
    expect(css).toContain("--wl-stagger");
  });
});

describe("theme contrast pairs", () => {
  const list = pairs as { fg: string; bg: string; role: string; reason?: string }[];

  it("covers every token the brief names", () => {
    expect(list.length).toBeGreaterThanOrEqual(21);
  });

  it.each(list.filter((p) => p.role === "text").map((p) => [p.fg, p.bg] as const))(
    "text %s on %s is at least 4.5:1",
    (fg, bg) => {
      expect(ratio(colour(fg), colour(bg))).toBeGreaterThanOrEqual(4.5);
    },
  );

  it.each(list.filter((p) => p.role === "non-text").map((p) => [p.fg, p.bg] as const))(
    "non-text %s on %s is at least 3:1",
    (fg, bg) => {
      expect(ratio(colour(fg), colour(bg))).toBeGreaterThanOrEqual(3);
    },
  );

  it("every exempt pair states a reason and is never a text pair", () => {
    const exempt = list.filter((p) => p.role === "exempt");
    expect(exempt.length).toBe(3);
    for (const p of exempt) {
      expect(p.reason?.trim().length).toBeGreaterThan(10);
      expect(list.some((q) => q.role === "text" && q.fg === p.fg)).toBe(false);
    }
  });

  it("functional borders use muted, and only dividers and card edges are hairline-exempt", () => {
    for (const bg of ["canvas", "surface"]) {
      expect(list.some((p) => p.role === "non-text" && p.fg === "muted" && p.bg === bg)).toBe(true);
    }
    const hair = list.find((p) => p.fg === "hairline");
    expect(hair?.reason).toMatch(/decorative/i);
    expect(hair?.reason).toMatch(/divider/i);
    expect(hair?.reason).toMatch(/card edge/i);
    expect(hair?.reason).toMatch(/never.*(input|control|boundar)/i);
  });

  it("only knows the three roles", () => {
    for (const p of list) expect(["text", "non-text", "exempt"]).toContain(p.role);
  });

  it("the ratio helper detects a regression", () => {
    expect(ratio(colour("placeholder"), colour("canvas"))).toBeLessThan(3);
    expect(ratio(colour("text"), colour("canvas"))).toBeGreaterThan(4.5);
  });
});
