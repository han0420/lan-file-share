import { defineConfig, presetWind3 } from "unocss";
import { readFileSync } from "node:fs";

const source = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const designLayer = [
  source("./styles/tokens.css"),
  source("./styles/shell.css"),
  source("./styles/content.css"),
].join("\n\n");

export default defineConfig({
  presets: [presetWind3()],
  theme: {
    colors: {
      paper: "var(--paper)",
      surface: "var(--surface)",
      raised: "var(--raised)",
      sunken: "var(--sunken)",
      soft: "var(--soft)",
      ink: "var(--ink)",
      ink2: "var(--ink-2)",
      muted: "var(--muted)",
      faint: "var(--faint)",
      line: "var(--line)",
      strong: "var(--line-strong)",
      accent: "var(--accent)",
      accentsoft: "var(--accent-soft)",
      accentline: "var(--accent-line)",
      danger: "var(--danger)",
      ok: "var(--ok)",
      warn: "var(--warn)",
      primary: "var(--primary)",
      primaryink: "var(--primary-ink)",
    },
    fontFamily: {
      sans: "var(--font-sans)",
      mono: "var(--font-mono)",
      display: "var(--font-display)",
    },
    borderRadius: {
      sm: "3px",
      DEFAULT: "5px",
      md: "7px",
      lg: "10px",
    },
    boxShadow: {
      dialog: "var(--shadow-dialog)",
    },
  },
  shortcuts: {
    "ui-row": "flex items-center gap-2",
    "ui-stack": "flex flex-col",
    "ui-scroll": "overflow-y-auto",
    "ui-border": "border border-line",
  },
  preflights: [{ getCSS: () => designLayer }],
});
