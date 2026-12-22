// Saved printers, discovery and adding printers.
import {
  applyConfig,
  defaultAddress,
  findSavedPrinter,
  hasDefaultPrinter,
  printerStatuses,
  refreshAllPrinterStatuses,
  refreshPrinterStatus,
  savedAddressSet,
  state,
} from "./app-state.ts";
import { els } from "./dom.ts";
import { renderOverview, updateNavBadges } from "./overview.ts";
import { refreshPrintLog } from "./print-log.ts";
import { escapeHtml } from "./print-log-view.ts";
import {
  applyStatusBadgeDom,
  buildPrinterInfoHtml,
  buildSavedPrintersHtml,
} from "./saved-printers-view.ts";
import {
  buildNoPrintersHtml,
  buildSearchErrorHtml,
  buildSearchResultsHtml,
  buildSearchingHtml,
  connectionStatusBadgeHtml,
} from "./search-results-view.ts";
import * as api from "./tauri-api.ts";
import type { AppConfig, PrinterInfo } from "./types.ts";

let lastDiscovered: PrinterInfo[] = [];
const editingAddresses = new Set<string>();

function syncMakeDefaultCheckboxes(): void {
  const checked = !hasDefaultPrinter();
  els.manualMakeDefault.checked = checked;
  els.virtualMakeDefault.checked = checked;
}

export function updateStatusBadgeInDom(address: string): void {
  const el = [...els.savedList.querySelectorAll<HTMLElement>(".status-badge")].find(
    (badge) => badge.dataset.statusAddress === address
  );
  if (!el) return;
  applyStatusBadgeDom(el, printerStatuses.get(address));
  updateNavBadges();
  renderOverview();
}

function bindStatusBadgeClicks(card: Element): void {
  card.querySelectorAll<HTMLElement>(".status-badge").forEach((badge) => {
    const run = (e: Event) => {
      e.preventDefault();
      const address = badge.dataset.statusAddress;
      if (address) void refreshPrinterStatus(address);
    };
    badge.addEventListener("click", run);
    badge.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === " ") run(e);
    });
  });
}

function fieldInput(card: Element, field: string): HTMLInputElement {
  const input = card.querySelector<HTMLInputElement>(`[data-field="${field}"]`);
  if (!input) throw new Error(`Missing field ${field}`);
  return input;
}

function renderSaved(list: PrinterInfo[] | null | undefined): void {
  els.savedList.innerHTML = buildSavedPrintersHtml(
    list,
    defaultAddress(),
    printerStatuses.all(),
    editingAddresses
  );

  els.savedList.querySelectorAll<HTMLElement>(".saved-card").forEach((card) => {
    const originalAddress = card.dataset.address;
    bindStatusBadgeClicks(card);

    card.querySelector<HTMLButtonElement>('[data-action="edit"]')?.addEventListener(
      "click",
      () => {
        if (!originalAddress) return;
        if (editingAddresses.has(originalAddress)) {
          editingAddresses.delete(originalAddress);
        } else {
          editingAddresses.add(originalAddress);
        }
        renderSaved(state.config?.addedPrinters || []);
      }
    );

    card
      .querySelector<HTMLButtonElement>('[data-action="recheck"]')
      ?.addEventListener("click", () => {
        if (originalAddress) void refreshPrinterStatus(originalAddress);
      });

    card
      .querySelector<HTMLButtonElement>('[data-action="info"]')
      ?.addEventListener("click", async (e) => {
        const btn = e.currentTarget as HTMLButtonElement;
        const printer = findSavedPrinter(originalAddress);
        const panel = card.querySelector<HTMLElement>("[data-info-panel]");
        if (!printer || !panel) return;
        btn.disabled = true;
        panel.classList.remove("hidden");
        panel.innerHTML = `<span class="badge neutral">Loading info…</span>`;
        try {
          const rows = await api.getPrinterInfo(printer);
          panel.innerHTML = buildPrinterInfoHtml(rows);
        } catch (err) {
          panel.innerHTML = `<span class="badge bad">${escapeHtml(String(err))}</span>`;
        } finally {
          btn.disabled = false;
        }
      });

    card
      .querySelector<HTMLButtonElement>('[data-action="test"]')
      ?.addEventListener("click", async (e) => {
        const btn = e.currentTarget as HTMLButtonElement;
        const printer = findSavedPrinter(originalAddress);
        const statusEl = card.querySelector<HTMLElement>("[data-test-status]");
        if (!printer || !statusEl) return;
        btn.disabled = true;
        statusEl.innerHTML = `<span class="badge neutral">Printing…</span>`;
        try {
          await api.testPrint(printer);
          statusEl.innerHTML = `<span class="badge ok">Test print sent</span>`;
          await refreshPrintLog();
        } catch (err) {
          statusEl.innerHTML = `<span class="badge bad">${escapeHtml(String(err))}</span>`;
        } finally {
          btn.disabled = false;
        }
      });

    const saveBtn = card.querySelector<HTMLButtonElement>('[data-action="save"]');
    saveBtn?.addEventListener("click", async (e) => {
      const btn = e.currentTarget as HTMLButtonElement;
      btn.disabled = true;
      try {
        const virtual = card.dataset.connection === "virtual";
        const config = await api.updatePrinter({
          originalAddress,
          name: fieldInput(card, "name").value.trim(),
          address: virtual ? originalAddress : fieldInput(card, "address").value.trim(),
          printPort: (() => {
            const portEl = card.querySelector<HTMLInputElement>('[data-field="printPort"]');
            if (!portEl) return 0;
            return Number(portEl.value) || 9100;
          })(),
          capturePath: virtual
            ? card.querySelector<HTMLInputElement>('[data-field="capturePath"]')?.value.trim() ??
              ""
            : null,
        });
        if (originalAddress) editingAddresses.delete(originalAddress);
        applyConfig(config);
        await refreshAllPrinterStatuses();
      } catch (err) {
        alert(String(err));
      } finally {
        btn.disabled = false;
      }
    });

    const defaultBtn = card.querySelector<HTMLButtonElement>('[data-action="default"]');
    if (defaultBtn) {
      defaultBtn.addEventListener("click", async () => {
        const printer = findSavedPrinter(originalAddress);
        if (!printer) return;
        applyConfig(await api.setDefaultPrinter(printer));
      });
    }

    const removeBtn = card.querySelector<HTMLButtonElement>('[data-action="remove"]');
    removeBtn?.addEventListener("click", async (e) => {
      const btn = e.currentTarget as HTMLButtonElement;
      if (btn.dataset.confirm !== "1") {
        btn.dataset.confirm = "1";
        btn.dataset.originalLabel = btn.textContent ?? "Remove";
        btn.textContent = "Confirm?";
        btn.classList.add("danger");
        const reset = () => {
          if (btn.dataset.confirm !== "1") return;
          btn.dataset.confirm = "0";
          btn.textContent = btn.dataset.originalLabel || "Remove";
          btn.classList.remove("danger");
        };
        setTimeout(reset, 4000);
        return;
      }
      btn.disabled = true;
      try {
        const config = await api.removeAddedPrinter(originalAddress);
        if (originalAddress) editingAddresses.delete(originalAddress);
        applyConfig(config);
      } catch (err) {
        btn.disabled = false;
        btn.dataset.confirm = "0";
        btn.textContent = btn.dataset.originalLabel || "Remove";
        btn.classList.remove("danger");
        console.error(err);
      }
    });
  });
  updateNavBadges();
}

/** Shows the printer part of a configuration. */
export function applyPrinters(config: AppConfig): void {
  printerStatuses.retain((config.addedPrinters || []).map((p) => p.address));
  renderSaved(config.addedPrinters || []);
  syncMakeDefaultCheckboxes();
}

async function searchPrinters(): Promise<void> {
  els.searchBtn.disabled = true;
  els.searchResults.classList.remove("hidden");
  els.searchResults.innerHTML = buildSearchingHtml();
  try {
    lastDiscovered = await api.discoverPrinters();
    if (!lastDiscovered.length) {
      els.searchResults.innerHTML = buildNoPrintersHtml();
      return;
    }
    els.searchResults.innerHTML = buildSearchResultsHtml(
      lastDiscovered,
      savedAddressSet(),
      !hasDefaultPrinter()
    );

    els.searchResults.querySelectorAll<HTMLButtonElement>("[data-save-idx]").forEach((btn) => {
      btn.addEventListener("click", async () => {
        const idx = Number(btn.dataset.saveIdx);
        const printer = lastDiscovered[idx];
        const makeDefault =
          els.searchResults.querySelector<HTMLInputElement>(
            `[data-make-default-idx="${idx}"]`
          )?.checked ?? false;
        applyConfig(await api.savePrinter(printer, makeDefault));
        els.searchResults.classList.add("hidden");
        await refreshAllPrinterStatuses();
      });
    });

    els.searchResults.querySelectorAll<HTMLButtonElement>("[data-test-idx]").forEach((btn) => {
      btn.addEventListener("click", async () => {
        const idx = Number(btn.dataset.testIdx);
        const printer = lastDiscovered[idx];
        const statusEl = els.searchResults.querySelector(`[data-status-idx="${idx}"]`);
        if (!statusEl) return;
        btn.disabled = true;
        statusEl.innerHTML = `<span class="badge neutral">Testing…</span>`;
        try {
          const status = await api.checkPrinterStatus(printer);
          statusEl.innerHTML = connectionStatusBadgeHtml(status);
        } catch (e) {
          statusEl.innerHTML = `<span class="badge bad">${escapeHtml(String(e))}</span>`;
        } finally {
          btn.disabled = false;
        }
      });
    });

    els.searchResults.querySelectorAll<HTMLAnchorElement>("[data-config-url]").forEach((link) => {
      link.addEventListener("click", async (ev) => {
        ev.preventDefault();
        try {
          const url = link.dataset.configUrl;
          if (url) await api.openUrl(url);
        } catch (err) {
          console.error(err);
        }
      });
    });
  } catch (e) {
    els.searchResults.innerHTML = buildSearchErrorHtml(e);
  } finally {
    els.searchBtn.disabled = false;
  }
}

export function bindPrinters(): void {
  els.toggleManualBtn.addEventListener("click", () => {
    const open = els.manualForm.classList.toggle("hidden") === false;
    els.toggleManualBtn.textContent = open ? "Hide manual form" : "Add manually";
  });

  els.searchBtn.addEventListener("click", searchPrinters);

  els.addVirtualBtn.addEventListener("click", async () => {
    const name = els.virtualName.value.trim();
    if (!name) {
      alert("Name is required.");
      return;
    }
    els.addVirtualBtn.disabled = true;
    try {
      applyConfig(
        await api.addVirtualPrinter({
          name,
          capturePath: els.virtualCapturePath.value.trim(),
          makeDefault: els.virtualMakeDefault.checked,
        })
      );
      els.virtualName.value = "";
      els.virtualCapturePath.value = "";
      await refreshAllPrinterStatuses();
    } catch (e) {
      alert(String(e));
    } finally {
      els.addVirtualBtn.disabled = false;
    }
  });

  els.addManualBtn.addEventListener("click", async () => {
    const address = els.manualAddress.value.trim();
    if (!address) {
      alert("Address is required.");
      return;
    }
    els.addManualBtn.disabled = true;
    try {
      applyConfig(
        await api.addManualPrinter({
          name: els.manualName.value.trim(),
          address,
          printPort: Number(els.manualPort.value) || 9100,
          makeDefault: els.manualMakeDefault.checked,
        })
      );
      els.manualName.value = "";
      els.manualAddress.value = "";
      els.manualPort.value = "9100";
      els.manualForm.classList.add("hidden");
      els.toggleManualBtn.textContent = "Add manually";
      await refreshAllPrinterStatuses();
    } catch (e) {
      alert(String(e));
    } finally {
      els.addManualBtn.disabled = false;
    }
  });
}
