// Starts the settings window and connects its parts.
import {
  applyConfig,
  defaultAddress,
  onConfigApplied,
  onPrinterStatusChange,
  refreshAllPrinterStatuses,
  refreshPrinterStatus,
} from "./app-state.ts";
import { els } from "./dom.ts";
import { loadIndependently } from "./load.ts";
import { bindNavigation, showPane } from "./navigation.ts";
import { renderOverview } from "./overview.ts";
import { bindPrintLog, refreshPrintLog } from "./print-log.ts";
import { applyPrinters, bindPrinters, updateStatusBadgeInDom } from "./printers.ts";
import { applySettings, bindSettings, refreshHttpStatus, showLoadFailure } from "./settings.ts";
import * as api from "./tauri-api.ts";
import { bindTransfer } from "./transfer.ts";
import { checkForUpdates, refreshUpdateStatus, showUpdateStatus } from "./updates.ts";
import { bindWebsites, highlightPendingOrigin, refreshOriginPermissions } from "./websites.ts";

// The overview reads what the other views store, so it renders last.
onConfigApplied(applySettings);
onConfigApplied(applyPrinters);
onConfigApplied(renderOverview);
onPrinterStatusChange(updateStatusBadgeInDom);

bindSettings();
bindTransfer();
bindPrintLog();
bindWebsites();
bindPrinters();
bindNavigation();

els.overviewRoot.addEventListener("click", (e) => {
  const target = e.target;
  if (!(target instanceof Element)) return;
  const btn = target.closest<HTMLButtonElement>("[data-overview-action]");
  if (!btn) return;
  const action = btn.dataset.overviewAction;
  if (action === "goto-printers") showPane("printers");
  if (action === "goto-sites") showPane("sites");
  if (action === "goto-prints") showPane("prints");
  if (action === "copy-api") {
    void navigator.clipboard.writeText(els.apiUrl.textContent || "").catch(console.error);
  }
  if (action === "recheck-default") {
    const addr = defaultAddress();
    if (addr) void refreshPrinterStatus(addr);
  }
  if (action === "check-update") void checkForUpdates();
  if (action === "open-release") {
    api.openReleasePage().catch((err) => console.error(err));
  }
  if (action === "install-update") {
    api.installUpdate().catch((err) => alert(String(err)));
  }
});

void api.onOriginPending((origin) => {
  showPane("sites");
  refreshOriginPermissions()
    .then(() => highlightPendingOrigin(origin))
    .catch((e) => console.error(e));
});

void api.onUpdateAvailable(showUpdateStatus);

api
  .onWindowFocused(() => {
    void refreshAllPrinterStatuses(true);
    refreshPrintLog().catch((e) => console.error(e));
  })
  .catch((e) => console.error(e));

async function load(): Promise<void> {
  applyConfig(await api.getConfig());
  // Slow printers must not hold back the other sections.
  await loadIndependently(
    {
      "server status": refreshHttpStatus,
      "printer status": () => refreshAllPrinterStatuses(),
      "print log": refreshPrintLog,
      "website permissions": refreshOriginPermissions,
      "update status": refreshUpdateStatus,
    },
    (name, e) => console.error(`Could not load ${name}:`, e)
  );
}

load().catch(showLoadFailure);
