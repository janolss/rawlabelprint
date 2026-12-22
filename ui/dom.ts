// Elements of the settings window, looked up once at startup.

function requireEl<T extends HTMLElement>(id: string): T {
  const el = document.getElementById(id);
  if (!el) throw new Error(`Missing element #${id}`);
  return el as T;
}

export const els = {
  listenAddress: requireEl<HTMLInputElement>("listenAddress"),
  listenAddressDisplay: requireEl<HTMLElement>("listenAddressDisplay"),
  port: requireEl<HTMLInputElement>("port"),
  browserPrintCompatible: requireEl<HTMLInputElement>("browserPrintCompatible"),
  debugLogging: requireEl<HTMLInputElement>("debugLogging"),
  allowLocalScripts: requireEl<HTMLInputElement>("allowLocalScripts"),
  httpStatus: requireEl<HTMLElement>("httpStatus"),
  saveHttpBtn: requireEl<HTMLButtonElement>("saveHttpBtn"),
  copyApiUrlBtn: requireEl<HTMLButtonElement>("copyApiUrlBtn"),
  savedList: requireEl<HTMLElement>("savedList"),
  searchBtn: requireEl<HTMLButtonElement>("searchBtn"),
  searchResults: requireEl<HTMLElement>("searchResults"),
  toggleManualBtn: requireEl<HTMLButtonElement>("toggleManualBtn"),
  manualForm: requireEl<HTMLElement>("manualForm"),
  manualName: requireEl<HTMLInputElement>("manualName"),
  manualAddress: requireEl<HTMLInputElement>("manualAddress"),
  manualPort: requireEl<HTMLInputElement>("manualPort"),
  manualMakeDefault: requireEl<HTMLInputElement>("manualMakeDefault"),
  addManualBtn: requireEl<HTMLButtonElement>("addManualBtn"),
  virtualName: requireEl<HTMLInputElement>("virtualName"),
  virtualCapturePath: requireEl<HTMLInputElement>("virtualCapturePath"),
  virtualMakeDefault: requireEl<HTMLInputElement>("virtualMakeDefault"),
  addVirtualBtn: requireEl<HTMLButtonElement>("addVirtualBtn"),
  launchAtLogin: requireEl<HTMLInputElement>("launchAtLogin"),
  themeSystem: requireEl<HTMLInputElement>("themeSystem"),
  themeLight: requireEl<HTMLInputElement>("themeLight"),
  themeDark: requireEl<HTMLInputElement>("themeDark"),
  apiUrl: requireEl<HTMLElement>("apiUrl"),
  printLogList: requireEl<HTMLElement>("printLogList"),
  refreshPrintLogBtn: requireEl<HTMLButtonElement>("refreshPrintLogBtn"),
  clearPrintLogBtn: requireEl<HTMLButtonElement>("clearPrintLogBtn"),
  originPendingList: requireEl<HTMLElement>("originPendingList"),
  originAllowedList: requireEl<HTMLElement>("originAllowedList"),
  originDeniedList: requireEl<HTMLElement>("originDeniedList"),
  exportPrintersBtn: requireEl<HTMLButtonElement>("exportPrintersBtn"),
  importPrintersBtn: requireEl<HTMLButtonElement>("importPrintersBtn"),
  importPrintersFile: requireEl<HTMLInputElement>("importPrintersFile"),
  transferStatus: requireEl<HTMLElement>("transferStatus"),
  overviewRoot: requireEl<HTMLElement>("overviewRoot"),
  navPrintersBadge: requireEl<HTMLElement>("navPrintersBadge"),
  navSitesBadge: requireEl<HTMLElement>("navSitesBadge"),
};
