import { describe, expect, it } from "vitest";
import pairs from "./theme.pairs.json";
import css from "./theme.css?raw";

function prop(name: string): string | undefined {
  const m = css.match(new RegExp(`${name}\\s*:\\s*([^;]+);`));
  return m?.[1]?.trim();
}

const COLORS: Record<string, string> = {
  canvas: "#fffaf1",
  surface: "#ffffff",
  hairline: "#f0e6d8",
  text: "#231f20",
  muted: "#766e65",
  placeholder: "#a39b91",
  accent: "#eb6200",
  "accent-ink": "#c24f00",
  sage: "#2a9d8f",
  "sage-ink": "#1f7a6f",
  marigold: "#f4a261",
  "marigold-surface": "#fdf0e3",
  coral: "#d9534f",
  "coral-ink": "#b3362f",
  "coral-surface": "#fbe3e2",
};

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
  it.each(Object.entries(COLORS))("--color-%s is %s", (name, hex) => {
    expect(prop(`--color-${name}`)).toBe(hex);
  });

  it("declares radii, fonts and the float shadow", () => {
    expect(prop("--radius-surface")).toBe("16px");
    expect(prop("--radius-input")).toBe("12px");
    expect(prop("--font-serif")).toContain("Playfair Display");
    expect(prop("--font-sans")).toContain("Plus Jakarta Sans");
    expect(prop("--font-mono")).toContain("JetBrains Mono");
    expect(prop("--shadow-float")).toBe("0 1px 2px rgba(35, 31, 32, 0.06)");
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

  it("only knows the three roles", () => {
    for (const p of list) expect(["text", "non-text", "exempt"]).toContain(p.role);
  });

  it("the ratio helper detects a regression", () => {
    expect(ratio("#a39b91", "#fffaf1")).toBeLessThan(3);
    expect(ratio("#231f20", "#fffaf1")).toBeGreaterThan(4.5);
  });
});
