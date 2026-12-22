// Server, startup and appearance settings.
import { applyConfig, state } from "./app-state.ts";
import { els } from "./dom.ts";
import { renderOverview } from "./overview.ts";
import { ResponseOrder } from "./response-order.ts";
import * as api from "./tauri-api.ts";
import { applyTheme, normalizeTheme } from "./theme.ts";
import type { AppConfig, ThemePreference } from "./types.ts";

const httpStatusOrder = new ResponseOrder();
let savedPortValue = "9100";

function selectedTheme(): ThemePreference {
  if (els.themeLight.checked) return "light";
  if (els.themeDark.checked) return "dark";
  return "system";
}

function setThemeRadios(preference: ThemePreference): void {
  els.themeSystem.checked = preference === "system";
  els.themeLight.checked = preference === "light";
  els.themeDark.checked = preference === "dark";
}

function updateApiUrl(): void {
  const host = els.listenAddress.value.trim() || "127.0.0.1";
  const port = savedPortValue;
  els.apiUrl.textContent = `http://${host}:${port}/`;
  els.listenAddressDisplay.textContent = host;
}

function updateSaveHttpBtn(): void {
  els.saveHttpBtn.disabled = els.port.value === savedPortValue;
}

export async function refreshHttpStatus(): Promise<void> {
  const token = httpStatusOrder.begin();
  let text: string;
  try {
    text = await api.getHttpStatus();
  } catch (e) {
    text = `error (${e})`;
  }
  if (!httpStatusOrder.accept(token)) return;
  state.httpStatusText = text;
  els.httpStatus.textContent = `Status: ${text}`;
  renderOverview();
}

export function showLoadFailure(error: unknown): void {
  els.httpStatus.textContent = `Failed to load: ${error}`;
}

/** Shows the settings part of a configuration. */
export function applySettings(config: AppConfig): void {
  els.listenAddress.value = "127.0.0.1";
  els.port.value = String(config.port ?? 9100);
  savedPortValue = els.port.value;
  updateSaveHttpBtn();
  els.launchAtLogin.checked = !!config.launchAtLogin;
  // Dev (`tauri dev`) must not register LaunchAgent against target/debug.
  if (import.meta.env.DEV) {
    els.launchAtLogin.disabled = true;
    els.launchAtLogin.title = "Disabled while running via tauri dev";
  } else {
    els.launchAtLogin.disabled = false;
    els.launchAtLogin.removeAttribute("title");
  }
  els.browserPrintCompatible.checked = config.browserPrintCompatible !== false;
  els.debugLogging.checked = !!config.debugLogging;
  els.allowLocalScripts.checked = !!config.allowLocalScripts;
  const theme = normalizeTheme(config.theme);
  setThemeRadios(theme);
  applyTheme(theme);
  updateApiUrl();
}

// Only Save & apply should submit a port that is still being edited.
async function persistSettings(port = Number(savedPortValue)): Promise<AppConfig> {
  // The command saves the whole form. Prevent a second submission with stale values.
  const controls = [
    els.port, els.saveHttpBtn, els.launchAtLogin, els.browserPrintCompatible,
    els.debugLogging, els.allowLocalScripts, els.themeSystem, els.themeLight, els.themeDark,
  ].filter((control) => !control.disabled);
  for (const control of controls) control.disabled = true;
  try {
    return await api.saveSettings({
      listenAddress: "127.0.0.1",
      port,
      launchAtLogin: els.launchAtLogin.checked,
      browserPrintCompatible: els.browserPrintCompatible.checked,
      debugLogging: els.debugLogging.checked,
      allowLocalScripts: els.allowLocalScripts.checked,
      theme: selectedTheme(),
    });
  } finally {
    for (const control of controls) control.disabled = false;
  }
}

export function bindSettings(): void {
  els.saveHttpBtn.addEventListener("click", async () => {
    if (!els.port.reportValidity()) return;
    els.saveHttpBtn.disabled = true;
    try {
      applyConfig(await persistSettings(Number(els.port.value)));
      await refreshHttpStatus();
    } catch (e) {
      els.port.value = savedPortValue;
      await refreshHttpStatus();
      els.httpStatus.textContent = `Status: ${state.httpStatusText}. Could not save port: ${e}`;
    } finally {
      updateSaveHttpBtn();
    }
  });

  els.copyApiUrlBtn.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(els.apiUrl.textContent || "");
      els.copyApiUrlBtn.textContent = "Copied";
      window.setTimeout(() => {
        els.copyApiUrlBtn.textContent = "Copy";
      }, 1500);
    } catch (e) {
      console.error(e);
    }
  });

  els.launchAtLogin.addEventListener("change", async () => {
    if (import.meta.env.DEV) {
      els.launchAtLogin.checked = !!state.config?.launchAtLogin;
      return;
    }
    try {
      applyConfig(await persistSettings());
    } catch (e) {
      console.error(e);
      if (state.config) applyConfig(state.config);
      alert(`Could not update startup preference: ${e}`);
    }
  });

  for (const radio of [els.themeSystem, els.themeLight, els.themeDark]) {
    radio.addEventListener("change", async () => {
      if (!radio.checked) return;
      const next = selectedTheme();
      applyTheme(next);
      try {
        applyConfig(await persistSettings());
      } catch (e) {
        console.error(e);
        if (state.config) applyConfig(state.config);
        alert(`Could not update appearance: ${e}`);
      }
    });
  }

  for (const checkbox of [els.browserPrintCompatible, els.debugLogging, els.allowLocalScripts]) {
    checkbox.addEventListener("change", async () => {
      try {
        state.config = await persistSettings();
      } catch (e) {
        console.error(e);
        if (state.config) applyConfig(state.config);
        alert(`Could not save setting: ${e}`);
      }
    });
  }

  els.port.addEventListener("input", updateSaveHttpBtn);
}
