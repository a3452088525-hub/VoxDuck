import type { SystemTheme } from "./types";

type Rgb = [number, number, number];

function luminance([r, g, b]: Rgb): number {
  const lin = (v: number) => {
    const c = v / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}

function contrast(a: Rgb, b: Rgb): number {
  const la = luminance(a);
  const lb = luminance(b);
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

function mix(a: Rgb, b: Rgb, t: number): Rgb {
  return [0, 1, 2].map((i) => Math.round(a[i] + (b[i] - a[i]) * t)) as Rgb;
}

let lastThemeKey = "";

/**
 * Mirror the Windows light/dark mode and accent colour onto the document.
 * The user can pick any accent, so two variants are nudged towards white/black
 * until they hold up on the current glass: `--ink-rgb` for text, and the more
 * vivid `--glow-rgb` for cables, sockets, fills and glows.
 */
export function syncTheme(theme: SystemTheme): void {
  const key = `${theme.is_dark}|${theme.accent_hex}`;
  if (key === lastThemeKey) return;
  lastThemeKey = key;

  document.body.classList.toggle("theme-dark", theme.is_dark);
  document.body.classList.toggle("theme-light", !theme.is_dark);

  const accent: Rgb = [theme.accent_r, theme.accent_g, theme.accent_b];
  const surface: Rgb = theme.is_dark ? [38, 42, 50] : [238, 241, 246];
  const pole: Rgb = theme.is_dark ? [255, 255, 255] : [6, 10, 18];
  const readable = (target: number): Rgb => {
    let c = accent;
    for (let t = 0.04; t < 1 && contrast(c, surface) < target; t += 0.04) c = mix(accent, pole, t);
    return c;
  };

  const root = document.documentElement.style;
  root.setProperty("--accent", theme.accent_hex);
  root.setProperty("--accent-rgb", accent.join(", "));
  root.setProperty("--ink-rgb", readable(theme.is_dark ? 6.5 : 4.8).join(", "));
  root.setProperty("--glow-rgb", readable(theme.is_dark ? 4 : 2).join(", "));
}

export function escapeHtml(s: string): string {
  return s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}
