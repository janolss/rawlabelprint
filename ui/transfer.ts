// Export and import of saved printers and website permissions.
import { applyConfig, refreshAllPrinterStatuses } from "./app-state.ts";
import { els } from "./dom.ts";
import * as api from "./tauri-api.ts";
import { refreshOriginPermissions } from "./websites.ts";

function downloadJson(filename: string, value: unknown): void {
  const blob = new Blob([JSON.stringify(value, null, 2) + "\n"], {
    type: "application/json",
  });
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = filename;
  link.click();
  URL.revokeObjectURL(url);
}

export function bindTransfer(): void {
  els.exportPrintersBtn.addEventListener("click", async () => {
    els.transferStatus.textContent = "";
    try {
      const config = await api.getConfig();
      downloadJson("rawlabelprint-printers.json", {
        defaultPrinter: config.defaultPrinter ?? null,
        addedPrinters: config.addedPrinters,
        allowedOrigins: config.allowedOrigins ?? [],
        deniedOrigins: config.deniedOrigins ?? [],
      });
      els.transferStatus.textContent = "Exported printers and websites.";
    } catch (e) {
      els.transferStatus.textContent = `Status: error (${e})`;
    }
  });

  els.importPrintersBtn.addEventListener("click", () => {
    els.importPrintersFile.value = "";
    els.importPrintersFile.click();
  });

  els.importPrintersFile.addEventListener("change", async () => {
    const file = els.importPrintersFile.files?.[0];
    if (!file) return;
    if (!confirm(
      "Replace saved printers and website permissions with this file? " +
      "Only import files you trust. Virtual printer capture paths will be cleared. " +
      "You can set them again under Printers."
    )) {
      els.importPrintersFile.value = "";
      return;
    }
    els.transferStatus.textContent = "";
    try {
      const payload = await file.text();
      applyConfig(await api.importPrintersAndWebsites(payload));
      await refreshAllPrinterStatuses();
      await refreshOriginPermissions();
      els.transferStatus.textContent = "Imported printers and websites. Virtual printer capture paths are set locally under Printers.";
    } catch (e) {
      els.transferStatus.textContent = `Status: error (${e})`;
    } finally {
      els.importPrintersFile.value = "";
    }
  });
}
