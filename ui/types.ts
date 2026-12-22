/** Mirrors Rust serde camelCase models used by Tauri commands. */

export interface PrinterInfo {
  name?: string | null;
  model: string;
  firmware?: string;
  serialNumber?: string;
  address: string;
  port?: number;
  printPort: number;
  configPort: number;
  /** `"network"` (TCP), `"usb"` (CDC/serial), or `"virtual"`. Defaults to network. */
  connection?: string;
  /** Append-only capture file for a virtual printer. */
  capturePath?: string | null;
}

export type ThemePreference = "system" | "light" | "dark";

export interface AppConfig {
  listenAddress: string;
  port: number;
  defaultPrinter?: PrinterInfo | null;
  addedPrinters: PrinterInfo[];
  launchAtLogin: boolean;
  browserPrintCompatible: boolean;
  debugLogging: boolean;
  allowLocalScripts: boolean;
  /** Settings window appearance; omit/legacy configs behave as system. */
  theme?: ThemePreference;
  allowedOrigins?: string[];
  deniedOrigins?: string[];
}

export interface OriginPermissions {
  allowed: string[];
  pending: string[];
  denied: string[];
}

export interface PrinterStatus {
  printPort: number;
  configPort: number;
  status: string;
  errorMessages: string[];
  warningMessages: string[];
  detail?: string | null;
}

export interface PrinterInfoRow {
  key: string;
  label: string;
  value: string;
}

export interface PrintLogEntry {
  id: number;
  timestampMs: number;
  route: string;
  printerName: string;
  printerAddress: string;
  printPort: number;
  dataPreview: string;
  dataBytes: number;
  truncated: boolean;
  ok: boolean;
  error?: string | null;
}

export interface UpdateStatus {
  current: string;
  latest?: string | null;
  url?: string | null;
  available: boolean;
  checkedAtMs?: number | null;
  error?: string | null;
  installError?: string | null;
  /** Installer downloaded and verified, waiting for restart. */
  readyToInstall?: boolean;
}

export type PrinterStatusKind = "checking" | "online" | "offline" | "busy" | "unknown";

export interface UiPrinterStatus {
  kind: PrinterStatusKind;
  detail?: string;
}
