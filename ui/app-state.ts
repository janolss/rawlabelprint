// State shared by the parts of the settings window.
import { PrinterStatusTracker } from "./printer-status.ts";
import { checkPrinterStatus as requestPrinterStatus } from "./tauri-api.ts";
import type {
  AppConfig,
  OriginPermissions,
  PrinterInfo,
  PrintLogEntry,
  UiPrinterStatus,
  UpdateStatus,
} from "./types.ts";

export const state = {
  config: null as AppConfig | null,
  printLog: [] as PrintLogEntry[],
  originPerms: { allowed: [], pending: [], denied: [] } as OriginPermissions,
  httpStatusText: "…",
  updateStatus: null as UpdateStatus | null,
  updateChecking: false,
};

const STATUS_DEBOUNCE_MS = 30_000;
const STATUS_CHECK_CONCURRENCY = 2;

const configListeners: ((config: AppConfig) => void)[] = [];
const statusListeners: ((address: string) => void)[] = [];

/** Registers a view that renders from the configuration. Views run in registration order. */
export function onConfigApplied(listener: (config: AppConfig) => void): void {
  configListeners.push(listener);
}

export function applyConfig(config: AppConfig): void {
  state.config = config;
  for (const listener of configListeners) listener(config);
}

export function onPrinterStatusChange(listener: (address: string) => void): void {
  statusListeners.push(listener);
}

async function checkPrinterStatus(printer: PrinterInfo): Promise<UiPrinterStatus> {
  const status = await requestPrinterStatus(printer);
  const kind = status.status;
  return {
    kind: kind === "online" || kind === "offline" || kind === "busy" ? kind : "unknown",
    detail: status.detail || status.errorMessages?.join(", ") || undefined,
  };
}

export const printerStatuses = new PrinterStatusTracker({
  check: checkPrinterStatus,
  onChange: (address) => {
    for (const listener of statusListeners) listener(address);
  },
  concurrency: STATUS_CHECK_CONCURRENCY,
  debounceMs: STATUS_DEBOUNCE_MS,
});

export function defaultAddress(): string | null {
  return state.config?.defaultPrinter?.address ?? null;
}

export function hasDefaultPrinter(): boolean {
  return !!state.config?.defaultPrinter;
}

export function savedAddressSet(): Set<string> {
  return new Set((state.config?.addedPrinters || []).map((p) => p.address));
}

export function findSavedPrinter(address: string | undefined): PrinterInfo | undefined {
  if (!address) return undefined;
  return (state.config?.addedPrinters || []).find((p) => p.address === address);
}

export async function refreshPrinterStatus(address: string): Promise<void> {
  const printer = findSavedPrinter(address);
  if (printer) await printerStatuses.refresh(printer);
}

export async function refreshAllPrinterStatuses(respectDebounce = false): Promise<void> {
  await printerStatuses.refreshAll(state.config?.addedPrinters || [], respectDebounce);
}
