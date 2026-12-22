# RawLabelPrint

macOS (Apple Silicon), Linux (Pop!_OS / Ubuntu 24.04+) and Windows 10/11 tray app for browser-based raw label printing.

**End users:** see [Getting Started](docs/getting-started.md) (tray **Getting Started…** opens the HTML render in your browser). Edit the Markdown, then run `npm run docs:getting-started` (also runs before `tauri` build/dev).

The app:

- Lives in the menu bar / system tray
- Exposes a localhost HTTP API (default `http://127.0.0.1:9100`)
- Discovers Zebra printers on the LAN via UDP broadcast on port **4201** (Browser Print protocol)
- Discovers Zebra **USB** printers that expose a CDC/ACM serial port (USB vendor ID `0x0A5F`)
- Sends raw data (**ZPL/EPL/…**) **directly** over TCP `:9100` (network) or USB serial — not via CUPS
- Optional **Compatible mode**: same HTTP surface as Zebra Browser Print so existing `BrowserPrint.js` pages work as a drop-in in mixed environments

## First label

1. Launch RawLabelPrint (menu bar / system tray icon).
2. Search or add the printer and save it. A search result is not printable until it is saved.
3. Serve this repo over HTTP. Opening a local HTML file directly does not provide an approvable website origin.

```bash
python3 -m http.server 8080 --bind 127.0.0.1
```

- Simple API: [test/quickstart-simple.html](test/quickstart-simple.html) → `http://127.0.0.1:8080/test/quickstart-simple.html`
- BrowserPrint (Compatible mode on; build the client first with `npm run build:browserprint` if `browserprint-client/dist/` is missing): [test/quickstart-browserprint.html](test/quickstart-browserprint.html) → `http://127.0.0.1:8080/test/quickstart-browserprint.html`

4. Send a test job from the example page. Approve `http://127.0.0.1:8080` under **Websites → Pending**, then try again.

## Quick start (simple API)

List printers (GET):

```
http://127.0.0.1:9100/
```

Response shape:

```json
[{ "Name": "ZD421 (192.168.1.50)" }]
```

Print (GET):

```
http://127.0.0.1:9100/?printer=ZD421%20(192.168.1.50)&data=^XA...^XZ
```

Print (POST):

```json
{
  "printer": "ZD421 (192.168.1.50)",
  "data": "^XA^FO50,50^A0N,40,40^FDHello^FS^XZ"
}
```

If `printer` is omitted/empty, the **default printer** selected in Settings is used.

Only printers saved in Settings are listed or printed. A search result is not visible to clients until it is saved.

With the local server running, open `http://127.0.0.1:8080/test/index.html` for an interactive test.

## Website access and local data

An approved website can list all saved printers and send raw commands to them. In Compatible mode it can also read printer replies and use `sendUrl`. Approve only sites you trust with these operations. The origin check relies on browser headers. Local programs can supply their own headers, so it cannot authenticate them.

Approve each HTTP or HTTPS origin under **Websites → Pending**. Use the scheme, host and optional port, for example `https://app.example:8443`. Paths and trailing slashes are invalid. The app ignores invalid entries in older local settings at startup and rejects imports containing invalid website entries before replacing any settings.

Requests with a malformed, repeated or `null` origin are rejected even when local scripts are enabled. Requests without `Origin` are blocked by default. **Allow local scripts** permits them only when `Sec-Fetch-Site`, `Sec-Fetch-Mode` and `Sec-Fetch-Dest` are also absent, as with a typical curl request. The app retains up to 128 denied websites, dropping the oldest denial when the list is full. The removed site can request approval again and remains blocked until approved. The origin gate applies to all HTTP endpoints, including `/config`.

Import replaces saved printers and website permissions, including approvals. Import only trusted files. Imported virtual printers have their capture paths cleared. A configured capture file receives raw job data in append mode and remains on disk when the log is cleared.

**Capture recent print requests** keeps up to 50 jobs in memory for inspection and resending. Virtual printers always log jobs. Label data can contain personal information, so clear recent prints after troubleshooting and restrict access to capture files.

### HTTP limits

`sendUrl` loads `http://` resources. Loopback, link-local, and multicast addresses are rejected. Private LAN addresses are allowed. The 10-second fetch limit includes waiting for a download slot, DNS resolution and the HTTP transfer.

HTTP printer operations share four slots with status and printer information checks. Checks can use at most two slots together, leaving at least two available for HTTP operations when only checks are running. A check that cannot acquire a slot reports **Busy**.

BrowserPrint reads stop after 2 seconds or 64 KiB per reply, whichever comes first. Before a new query, the app allows up to 100 ms and 64 KiB to discard stale data.

For valid website origins, CORS responses include the origin in `Access-Control-Allow-Origin` and set `Vary: Origin`, including on permission denials. Preflight requests do not queue approval prompts.

## Compatible mode (Zebra Browser Print API)

Enabled by default in Settings (“Compatible mode”). When on, the same endpoints that `BrowserPrint-3.x.js` calls are available:

| Method | Path | Purpose |
|---|---|---|
| GET/POST | `/available` | List devices as `{ "printer": [ Device, … ], "deviceList": […] }` |
| GET/POST | `/default` / `/default?type=printer` | Default device JSON, or empty body if none |
| GET | `/config` | Application configuration stub |
| POST | `/write` | JSON (`device.send` / `sendUrl`) **or** multipart `json`+`blob` (`device.sendFile`) → TCP RAW write |
| POST | `/read` | `{ "device": { "uid", … } }` → short read on same TCP session |
| POST | `/convert` | BrowserPrint convert / `convertAndSendFile` (raw ZPL passthrough; image/PDF conversion not supported) |
| POST | `/convert/scan` | BrowserPrint `scanImage` stub (same limits as `/convert`) |

Device `uid` is the printer serial when known, otherwise `net:<ip>:<printPort>` (network) or `usb:<device-path>` (USB).

`/write` accepts both BrowserPrint body styles:

- **JSON** (from `device.send`): `{ "device": { "uid", … }, "data": "^XA…" }`
- **multipart/form-data** (from `device.sendFile`): field `json` = `{ "device": { … } }`, field `blob` = raw bytes (ZPL/PDF/…)

Web apps that already use Zebra’s JS library (`BrowserPrint.getDefaultDevice` / `getLocalDevices` / `device.send` / `device.sendFile`) can keep pointing at `http://127.0.0.1:9100/` without code changes — use RawLabelPrint on macOS (Apple Silicon), Linux, or Windows machines and official Browser Print elsewhere.

### Drop-in JS client

This repo includes an independent TypeScript **drop-in** for Zebra `BrowserPrint-3.1.250` *and* `BrowserPrint-Zebra-1.1.250` under [`browserprint-client/`](browserprint-client/) (globals `BrowserPrint` and `Zebra`, `fetch` + timeouts). One script replaces both Zebra files. Build with `npm run build:browserprint`, then:

```html
<script src="browserprint-client/dist/BrowserPrint.min.js"></script>
```

With Compatible mode enabled and the local server running, open `http://127.0.0.1:8080/test/browserprint.html`.

Disable Compatible mode in Settings if you only want the simple `/` API.

## Configure (Settings)

1. Launch **RawLabelPrint** (tray icon appears).
2. Click the tray icon (or **Settings…**).
3. Click **Search Zebra printers**, wait ~5 seconds (LAN + USB), then **Save & set default**.
4. Optionally add a **network** printer manually (name, IP, print port). USB printers come from Search.
5. Adjust HTTP port if needed and **Save & apply** (bind address is fixed to `127.0.0.1`).
6. Keep **Compatible mode** on for BrowserPrint.js clients.
7. New release installations enable **Launch at login** by default. Turn it off under **Startup** if you prefer to start the app manually. Development builds skip autostart registration.

### USB printers (macOS, Linux & Windows)

USB support targets Zebra printers that appear as a **CDC/ACM serial** device (not CUPS queues, not bare `usblp`-only devices).

1. Connect the printer over USB and run **Search Zebra printers**.
2. Save the USB result as default (or keep it in Saved printers).
3. Print via the usual localhost API / BrowserPrint.js — transport is chosen from the saved `connection` field.

**Linux permissions:** the `.deb` installs `/etc/udev/rules.d/99-rawlabelprint-zebra.rules` so VID `0a5f` is accessible without root. After installing the package, replug the printer or run:

```bash
sudo udevadm control --reload-rules
sudo udevadm trigger
```

If open still fails with permission denied, ensure the rule is present or add your user to `dialout` / `lp`, then replug.

**macOS:** CDC devices usually appear under `/dev/cu.usbmodem…` with no extra setup.

**Windows:** only printers exposed as a COM port are found, which requires the Zebra CDC/COM driver (the default `usbprint` driver is not supported yet; use network printing or install the CDC driver). The port must not be open in another program.

### macOS Local Network

On macOS 15+, allow **RawLabelPrint** under **System Settings → Privacy & Security → Local Network**.  
The app browses Bonjour (`_printer._tcp`) at startup to trigger that prompt (menu bar apps otherwise often never show it).  

UDP discovery can succeed while TCP `:9100` still fails with `No route to host (os error 65)` until Local Network is fully granted for the same `.app` you actually run (prefer one install: `/Applications/RawLabelPrint.app`, not a `target/release/...` copy).

### Tray status (all platforms)

The tray icon has three states:

| State | Looks like | When |
| --- | --- | --- |
| Idle | Normal glyph | Nothing needs attention |
| Attention | Dot badge (coloured on Linux/Windows; silhouette on macOS) | Update available, or a website is waiting for print approval |
| Error | Alert badge | Default printer is offline / unreachable |

Priority is **error > attention > idle**. Tooltip and tray menu rows spell out the reasons. A website that needs approval still opens **Settings** automatically; the attention icon remains if you close the window without deciding.

Desktop notifications fire once when a reason becomes active (not on every status poll). Allow notifications for RawLabelPrint in the OS if prompted. On Windows, notifications work reliably for installed builds (dev runs may show a PowerShell name/icon).

### Linux system tray

Pop!_OS typically includes AppIndicator support. On plain GNOME without an AppIndicator extension, the tray icon may be missing — the app still runs and can be opened from the application menu (desktop entry). The tray glyph flips black/white with the desktop colour scheme; status badges stay coloured.

### Windows tray and firewall

The tray icon may be hidden in the taskbar overflow area (^); drag it out to keep it visible. On first run, allow RawLabelPrint through Windows Defender Firewall (private networks) so UDP discovery on port 4201 works.

### Config location

- **macOS:** `~/Library/Application Support/se.rawlabelprint.desktop/config.json`
- **Linux:** `~/.local/share/se.rawlabelprint.desktop/config.json`
- **Windows:** `%APPDATA%\se.rawlabelprint.desktop\config.json`

Field names and types are described in [docs/config.schema.json](docs/config.schema.json). The running app does not load that file.

## Develop

The [settings window capability](src-tauri/capabilities/default.json) grants event listening and cleanup for focus changes, pending websites and updates. Its URL opener accepts HTTP links for printer configuration pages. Rust manages window visibility, the tray, notifications, autostart and release links. See [Tauri capabilities](https://v2.tauri.app/security/capabilities/).

### macOS

Prerequisites: Node.js `^20.19.0 || >=22.12.0`, Rust (stable), Xcode command line tools.

```bash
npm install
npm run tauri dev
```

### Linux (Pop!_OS / Ubuntu 24.04+)

Prerequisites: Node.js `^20.19.0 || >=22.12.0`, Rust (stable), and:

```bash
sudo apt-get update
sudo apt-get install -y \
  libwebkit2gtk-4.1-dev \
  libgtk-3-dev \
  libayatana-appindicator3-dev \
  librsvg2-dev \
  patchelf \
  libssl-dev \
  libudev-dev \
  build-essential
```

```bash
npm install
npm run tauri dev
```

### Windows

Prerequisites: Node.js `^20.19.0 || >=22.12.0`, Rust (stable, MSVC toolchain), Visual Studio Build Tools (C++ workload) and WebView2 (included in Windows 11).

```powershell
npm install
npm run tauri dev
```

## Build

### DMG for Apple Silicon

On an Apple Silicon Mac:

```bash
npm install
npm run tauri build
```

Artifacts:

- `src-tauri/target/release/bundle/macos/RawLabelPrint.app`
- `src-tauri/target/release/bundle/dmg/RawLabelPrint_*.dmg`

### Automatic updates on Apple Silicon

Install the first version with update support manually by dragging RawLabelPrint from
the DMG into Applications. Launch it from there. When a newer release is available,
the app downloads and verifies it in the background. Choose **Restart to update**
in the menu bar to install it. If installation fails, choose **Retry and restart**
in the overview or retry from the menu bar. The app keeps the verified package
in memory while that release remains current.

The release workflow builds the DMG and publishes `RawLabelPrint.app.tar.gz` with
its Tauri signature in the `darwin-aarch64` entry of `latest.json`. It uses the same
Tauri signing secrets as Windows and Linux. The macOS app itself is ad-hoc signed
in CI and is not notarized. Gatekeeper may require approval on first launch.

### Signing / notarization

Set the signing identity via environment variable (do **not** commit it in `tauri.conf.json`):

```bash
export APPLE_SIGNING_IDENTITY="Apple Development: you@example.com (TEAMID)"
npm run tauri build
```

List available identities with `security find-identity -v -p codesigning`. Or put the export in a local untracked file (e.g. `.envrc` / direnv). The env var overrides `bundle.macOS.signingIdentity` if that key is ever set.

For distribution outside your own Mac:

1. Apple **Developer ID Application** certificate
2. Configure notarization env vars (`APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID`, …) — see [Tauri macOS signing](https://v2.tauri.app/distribute/sign/macos/)
3. Rebuild; Gatekeeper will accept the notarized DMG

Without notarization: distribute the DMG and instruct users to **right-click → Open** the first time (or allow under System Settings → Privacy & Security). macOS may also ask for **Local Network** permission (required for UDP discovery / TCP print).

### `.deb` for Linux (Pop!_OS / Ubuntu)

On Ubuntu 24.04+ or Pop!_OS (with the Linux dependencies above):

```bash
npm install
npm run tauri build
```

Artifact:

- `src-tauri/target/release/bundle/deb/RawLabelPrint_*.deb`

Install:

```bash
sudo apt install ./src-tauri/target/release/bundle/deb/RawLabelPrint_*.deb
```

### NSIS installer for Windows

```powershell
npm install
npm run tauri build -- --bundles nsis
```

Artifact: `src-tauri/target/release/bundle/nsis/RawLabelPrint_*-setup.exe` (per-user install). The installer is unsigned, so SmartScreen shows a warning until it is code-signed.

## Project layout

| Path | Role |
|---|---|
| `ui/` | Settings UI (Vite + TypeScript). `main.ts` wires one module per pane; `tauri-api.ts` wraps the Tauri commands |
| `src-tauri/` | Rust: tray, HTTP API, UDP/USB discovery, TCP/USB print |
| `src-tauri/src/commands/` | Tauri commands for settings, printers, websites, print log and updates |
| `src-tauri/src/config/` | Configuration model, website permissions, saved printers, validation, storage and import |
| `src-tauri/src/http_server/` | Local HTTP API: simple API, BrowserPrint routes, origin checks, URL fetches |
| `src-tauri/src/print/` | Printer transport, replies, BrowserPrint sessions, status, printer info and virtual printers |
| `src-tauri/udev/` | Linux udev rule for Zebra USB (packaged in `.deb`) |
| `browserprint-client/` | Drop-in JS client replacing BrowserPrint-3.1.250 + BrowserPrint-Zebra-1.1.250 |
| `test/` | Browser API smoke-test pages |
| `reference/` | Reference implementations (local only, gitignored) |

## Notes

- Do not run Zebra Browser Print at the same time (both use UDP **4201** / HTTP **9100**).
- Network printers must be reachable on the LAN (Wi‑Fi/Ethernet). USB printers need a CDC/ACM serial interface (Zebra VID `0x0A5F`); CUPS-only / `usblp`-only devices are out of scope for this MVP.
- HTTPS on port **9101** (Safari + https pages) is not implemented yet; use HTTP pages or Chrome against port **9100**.

## Contributing

See [CONTRIBUTING.md](.github/CONTRIBUTING.md).

## Security

To report a vulnerability, see [SECURITY.md](.github/SECURITY.md).

## License

Licensed under the [MIT License](LICENSE).
