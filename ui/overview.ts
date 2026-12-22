import { defaultAddress, printerStatuses, state } from "./app-state.ts";
import { els } from "./dom.ts";
import { buildOverviewHtml } from "./overview-view.ts";

export function updateNavBadges(): void {
  const pending = state.originPerms.pending.length;
  if (pending > 0) {
    els.navSitesBadge.textContent = String(pending);
    els.navSitesBadge.classList.remove("hidden", "bad");
    els.navSitesBadge.classList.add("warn");
  } else {
    els.navSitesBadge.textContent = "";
    els.navSitesBadge.classList.add("hidden");
  }

  const def = defaultAddress();
  const offline = def ? printerStatuses.get(def)?.kind === "offline" : false;
  if (offline) {
    els.navPrintersBadge.textContent = "!";
    els.navPrintersBadge.classList.remove("hidden", "warn");
    els.navPrintersBadge.classList.add("bad");
  } else {
    els.navPrintersBadge.textContent = "";
    els.navPrintersBadge.classList.add("hidden");
  }
}

export function renderOverview(): void {
  const defAddr = defaultAddress();
  els.overviewRoot.innerHTML = buildOverviewHtml({
    httpStatus: state.httpStatusText,
    defaultPrinter: state.config?.defaultPrinter ?? null,
    defaultStatus: defAddr ? printerStatuses.get(defAddr) : undefined,
    perms: state.originPerms,
    lastLog: state.printLog[0] ?? null,
    update: state.updateStatus,
    updateChecking: state.updateChecking,
  });
}
