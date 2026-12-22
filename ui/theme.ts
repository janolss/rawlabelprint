import type { ThemePreference } from "./types.ts";

let themePreference: ThemePreference = "system";
let systemThemeMql: MediaQueryList | null = null;

export function normalizeTheme(value: unknown): ThemePreference {
  return value === "light" || value === "dark" || value === "system" ? value : "system";
}

function resolveTheme(preference: ThemePreference): "light" | "dark" {
  if (preference === "light" || preference === "dark") return preference;
  return matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

function onSystemThemeChange(): void {
  if (themePreference === "system") {
    document.documentElement.dataset.theme = resolveTheme("system");
  }
}

/** Apply Settings appearance; listens to OS changes only while preference is system. */
export function applyTheme(preference: ThemePreference): void {
  themePreference = preference;
  document.documentElement.dataset.theme = resolveTheme(preference);

  if (!systemThemeMql) {
    systemThemeMql = matchMedia("(prefers-color-scheme: dark)");
  }
  systemThemeMql.removeEventListener("change", onSystemThemeChange);
  if (preference === "system") {
    systemThemeMql.addEventListener("change", onSystemThemeChange);
  }
}
