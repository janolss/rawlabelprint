// Typed wrappers for the Tauri commands, events and plugins the settings window uses.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { openUrl as openExternalUrl } from "@tauri-apps/plugin-opener";
import type {
  AppConfig,
  OriginPermissions,
  PrinterInfo,
  PrinterInfoRow,
  PrinterStatus,
  PrintLogEntry,
  ThemePreference,
  UpdateStatus,
} from "./types.ts";

export interface SettingsInput {
  listenAddress: string;
  port: number;
  launchAtLogin: boolean;
  browserPrintCompatible: boolean;
  debugLogging: boolean;
  allowLocalScripts: boolean;
  theme: ThemePreference;
}

export interface PrinterUpdate {
  originalAddress: string | undefined;
  name: string;
  address: string | undefined;
  printPort: number;
  capturePath: string | null;
}

export type OriginCommand =
  | "approve_origin"
  | "deny_origin"
  | "remove_denied_origin"
  | "revoke_origin";

export const getConfig = () => invoke<AppConfig>("get_config");

export const saveSettings = (settings: SettingsInput) =>
  invoke<AppConfig>("save_settings", { ...settings });

export const getHttpStatus = () => invoke<string>("get_http_status");

export const discoverPrinters = () => invoke<PrinterInfo[]>("discover_printers");

export const checkPrinterStatus = (printer: PrinterInfo) =>
  invoke<PrinterStatus>("check_printer_status", { printer });

export const getPrinterInfo = (printer: PrinterInfo) =>
  invoke<PrinterInfoRow[]>("get_printer_info", { printer });

export const testPrint = (printer: PrinterInfo) => invoke("test_print", { printer });

export const savePrinter = (printer: PrinterInfo, makeDefault: boolean) =>
  invoke<AppConfig>("save_printer", { printer, makeDefault });

export const addManualPrinter = (printer: {
  name: string;
  address: string;
  printPort: number;
  makeDefault: boolean;
}) => invoke<AppConfig>("add_manual_printer", printer);

export const addVirtualPrinter = (printer: {
  name: string;
  capturePath: string;
  makeDefault: boolean;
}) => invoke<AppConfig>("add_virtual_printer", printer);

export const updatePrinter = (update: PrinterUpdate) =>
  invoke<AppConfig>("update_printer", { ...update });

export const setDefaultPrinter = (printer: PrinterInfo) =>
  invoke<AppConfig>("set_default_printer", { printer });

export const removeAddedPrinter = (address: string | undefined) =>
  invoke<AppConfig>("remove_added_printer", { address });

export const importPrintersAndWebsites = (payload: string) =>
  invoke<AppConfig>("import_printers_and_websites", { payload });

export const getOriginPermissions = () =>
  invoke<OriginPermissions>("get_origin_permissions");

export const changeOriginPermission = (command: OriginCommand, origin: string) =>
  invoke<OriginPermissions>(command, { origin });

export const getPrintLog = () => invoke<PrintLogEntry[]>("get_print_log");

export const clearPrintLog = () => invoke("clear_print_log");

export const resendPrintLog = (id: number) => invoke("resend_print_log", { id });

export const getUpdateStatus = () => invoke<UpdateStatus>("get_update_status");

export const checkForUpdates = () => invoke<UpdateStatus>("check_for_updates");

export const openReleasePage = () => invoke("open_release_page");

export const installUpdate = () => invoke("install_update");

export const openUrl = (url: string) => openExternalUrl(url);

export const onOriginPending = (handler: (origin: string | undefined) => void) =>
  listen("origin-pending", (event) =>
    handler(typeof event.payload === "string" ? event.payload : undefined)
  );

export const onUpdateAvailable = (handler: (status: UpdateStatus) => void) =>
  listen<UpdateStatus>("update-available", (event) => handler(event.payload));

export const onWindowFocused = (handler: () => void) =>
  getCurrentWindow().onFocusChanged(({ payload: focused }) => {
    if (focused) handler();
  });
