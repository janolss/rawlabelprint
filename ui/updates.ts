import { state } from "./app-state.ts";
import { renderOverview } from "./overview.ts";
import { ResponseOrder } from "./response-order.ts";
import * as api from "./tauri-api.ts";
import type { UpdateStatus } from "./types.ts";

const updateStatusOrder = new ResponseOrder();

export async function refreshUpdateStatus(): Promise<void> {
  const token = updateStatusOrder.begin();
  const status = await api.getUpdateStatus();
  if (!updateStatusOrder.accept(token)) return;
  state.updateStatus = status;
  renderOverview();
}

export async function checkForUpdates(): Promise<void> {
  state.updateChecking = true;
  renderOverview();
  try {
    const status = await api.checkForUpdates();
    updateStatusOrder.acceptCompleted();
    state.updateStatus = status;
  } catch (e) {
    console.error(e);
  } finally {
    state.updateChecking = false;
    renderOverview();
  }
}

/** Shows a status the backend pushed after its own check. */
export function showUpdateStatus(status: UpdateStatus): void {
  updateStatusOrder.acceptCompleted();
  state.updateStatus = status;
  renderOverview();
}
