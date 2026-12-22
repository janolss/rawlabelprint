import { state } from "./app-state.ts";
import { els } from "./dom.ts";
import { renderOverview, updateNavBadges } from "./overview.ts";
import { escapeHtml } from "./print-log-view.ts";
import { ResponseOrder } from "./response-order.ts";
import * as api from "./tauri-api.ts";
import type { OriginPermissions } from "./types.ts";

const originPermsOrder = new ResponseOrder();

function renderOriginPermissions(perms: OriginPermissions): void {
  state.originPerms = perms;
  if (!perms.pending.length) {
    els.originPendingList.innerHTML = "";
  } else {
    els.originPendingList.innerHTML = perms.pending
      .map(
        (origin) => `
      <div class="origin-row" data-origin="${escapeHtml(origin)}">
        <span class="badge warn">Pending</span>
        <span class="origin-url" title="${escapeHtml(origin)}">${escapeHtml(origin)}</span>
        <div class="button-row inline">
          <button type="button" data-origin-action="approve">Allow</button>
          <button type="button" data-origin-action="deny">Deny</button>
        </div>
      </div>`
      )
      .join("");
  }

  const denied = perms.denied ?? [];
  if (!denied.length) {
    els.originDeniedList.innerHTML = "";
  } else {
    els.originDeniedList.innerHTML = denied
      .map(
        (origin) => `
      <div class="origin-row" data-origin="${escapeHtml(origin)}">
        <span class="badge bad">Denied</span>
        <span class="origin-url" title="${escapeHtml(origin)}">${escapeHtml(origin)}</span>
        <div class="button-row inline">
          <button type="button" data-origin-action="forget">Remove</button>
        </div>
      </div>`
      )
      .join("");
  }

  if (!perms.allowed.length) {
    els.originAllowedList.innerHTML =
      '<div class="printer-card muted">No websites approved yet</div>';
  } else {
    els.originAllowedList.innerHTML = perms.allowed
      .map(
        (origin) => `
      <div class="origin-row" data-origin="${escapeHtml(origin)}">
        <span class="badge ok">Allowed</span>
        <span class="origin-url" title="${escapeHtml(origin)}">${escapeHtml(origin)}</span>
        <div class="button-row inline">
          <button type="button" class="danger" data-origin-action="revoke">Remove</button>
        </div>
      </div>`
      )
      .join("");
  }
  updateNavBadges();
  renderOverview();
}

export async function refreshOriginPermissions(): Promise<void> {
  const token = originPermsOrder.begin();
  try {
    const perms = await api.getOriginPermissions();
    if (originPermsOrder.accept(token)) renderOriginPermissions(perms);
  } catch (e) {
    if (!originPermsOrder.accept(token)) return;
    els.originPendingList.innerHTML = "";
    els.originDeniedList.innerHTML = "";
    els.originAllowedList.innerHTML = `<div class="printer-card"><span class="badge bad">${escapeHtml(String(e))}</span></div>`;
  }
}

export function highlightPendingOrigin(origin?: string): void {
  const rows = [...els.originPendingList.querySelectorAll<HTMLElement>(".origin-row")];
  const target = origin
    ? rows.find((row) => row.dataset.origin === origin)
    : rows[0];
  if (!target) return;
  target.classList.add("highlight");
  target.scrollIntoView({ behavior: "smooth", block: "nearest" });
  window.setTimeout(() => target.classList.remove("highlight"), 2500);
}

async function handleOriginAction(
  action: string,
  origin: string,
  btn: HTMLButtonElement
): Promise<void> {
  btn.disabled = true;
  try {
    const command =
      action === "approve"
        ? "approve_origin"
        : action === "deny"
          ? "deny_origin"
          : action === "forget"
            ? "remove_denied_origin"
            : "revoke_origin";
    const perms = await api.changeOriginPermission(command, origin);
    originPermsOrder.acceptCompleted();
    renderOriginPermissions(perms);
  } catch (e) {
    console.error(e);
    alert(String(e));
  } finally {
    btn.disabled = false;
  }
}

function bindOriginListClicks(list: HTMLElement): void {
  list.addEventListener("click", (e) => {
    const target = e.target;
    if (!(target instanceof Element)) return;
    const btn = target.closest<HTMLButtonElement>("[data-origin-action]");
    if (!btn) return;
    const row = btn.closest<HTMLElement>("[data-origin]");
    const origin = row?.dataset.origin;
    const action = btn.dataset.originAction;
    if (!origin || !action) return;
    void handleOriginAction(action, origin, btn);
  });
}

export function bindWebsites(): void {
  bindOriginListClicks(els.originPendingList);
  bindOriginListClicks(els.originDeniedList);
  bindOriginListClicks(els.originAllowedList);
}
