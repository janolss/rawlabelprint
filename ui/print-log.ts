import { state } from "./app-state.ts";
import { els } from "./dom.ts";
import { renderOverview } from "./overview.ts";
import { buildPrintLogHtml, escapeHtml } from "./print-log-view.ts";
import { ResponseOrder } from "./response-order.ts";
import * as api from "./tauri-api.ts";
import type { PrintLogEntry } from "./types.ts";

const printLogOrder = new ResponseOrder();

function renderPrintLog(entries: PrintLogEntry[]): void {
  state.printLog = entries;
  els.printLogList.innerHTML = buildPrintLogHtml(entries);
  renderOverview();
}

export async function refreshPrintLog(): Promise<void> {
  const token = printLogOrder.begin();
  try {
    const entries = await api.getPrintLog();
    if (printLogOrder.accept(token)) renderPrintLog(entries);
  } catch (e) {
    if (!printLogOrder.accept(token)) return;
    els.printLogList.innerHTML = `<div class="printer-card"><span class="badge bad">${escapeHtml(String(e))}</span></div>`;
  }
}

export function bindPrintLog(): void {
  els.refreshPrintLogBtn.addEventListener("click", () => {
    refreshPrintLog().catch((e) => console.error(e));
  });

  els.clearPrintLogBtn.addEventListener("click", async () => {
    els.clearPrintLogBtn.disabled = true;
    try {
      await api.clearPrintLog();
      await refreshPrintLog();
    } catch (e) {
      console.error(e);
    } finally {
      els.clearPrintLogBtn.disabled = false;
    }
  });

  els.printLogList.addEventListener("click", async (e) => {
    const target = e.target;
    if (!(target instanceof Element)) return;
    const btn = target.closest<HTMLButtonElement>("[data-resend-id]");
    if (!btn) return;
    const id = Number(btn.dataset.resendId);
    if (!Number.isFinite(id)) return;
    btn.disabled = true;
    try {
      await api.resendPrintLog(id);
      await refreshPrintLog();
    } catch (err) {
      console.error(err);
      alert(`Resend failed: ${err}`);
    } finally {
      btn.disabled = false;
    }
  });
}
