<!-- Source for the tray “Getting Started…” page. Run: npm run docs:getting-started -->

# Getting Started with RawLabelPrint

RawLabelPrint is a small background app for **macOS**, **Windows**, and **Linux**. It lives in the menu bar / system tray and lets approved websites send raw label data (ZPL/EPL) straight to your saved Zebra printers.

You do not print through the normal system print dialog (CUPS). The website talks to RawLabelPrint on this computer, and RawLabelPrint talks to the printer.

---

## 1. Open Settings

1. Launch **RawLabelPrint**. An icon appears in the menu bar (macOS) or system tray (Windows / Linux).
2. Click the icon, or open the tray menu and choose **Settings…**.

Closing the Settings window hides it; the app keeps running. Use **Quit** in the tray menu to stop it.

On Windows the icon may sit in the taskbar overflow area (^). Drag it out so it stays visible.

---

## 2. Add your first printer

1. In Settings, open **Printers**.
2. Click **Search Zebra printers** and wait a few seconds (LAN and USB).
3. On the printer you want: optionally **Test connection**, check **Make default**, then **Save**.

A search result is **not** available to websites until you save it.

**Alternatives**

- **Add manually** — name, IP address, and print port (usually `9100`).
- **Virtual printer** — for testing without hardware (jobs appear under **Prints** even when capture of other jobs is off).

A virtual printer with a **Capture file** appends raw job data to that file. Anyone who can read the file can see the labels. Clearing **Recent prints** leaves the file intact.

Importing a file replaces your printers and website permissions. Only import files you trust. Import clears virtual printer capture paths. To save future jobs to a file, edit the virtual printer under **Printers**, enter a local **Capture file** path and save. This choice persists across restarts.

Use **Test print** on a saved printer to confirm RawLabelPrint can reach it. The status badge shows **Online** or **Offline** after a successful check. **Busy** means all available checks are in use. **Unknown** means the app could not determine the printer status. Click the badge to recheck.

---

## 3. Approve websites that print

Use an HTTP or HTTPS website. If you are testing a local HTML page, serve it over HTTP instead of opening the file directly.

The first time a website lists printers or sends a print job, RawLabelPrint blocks it until you allow that site.

1. Try printing (or listing printers) from the website.
2. Settings opens on **Websites**, with the site under **Pending**.
3. Click **Allow**, then try again from the website.

Approve only websites you trust with all saved printers. You can **Deny** a site or **Remove** an entry later. After 128 denials, each new denial removes the oldest entry. That website can ask again and still needs approval.

Leave **Allow local scripts** off unless you need tools like curl. Website approval cannot identify local programs, which can supply their own request headers.

---

## 4. If nothing prints

Work through this short checklist:

| Check | What to do |
|-------|------------|
| Is RawLabelPrint running? | Look for the tray icon. Launch the app if it is missing. |
| Is a printer saved and set as default? | **Printers** — save at least one printer; set a default if the website does not name a printer. |
| Is the printer Online? | **Test print** or **↻**. Fix network/USB, then try again. |
| Is the website Allowed? | **Websites** — pending sites need **Allow**. Remove a **Denied** entry and try again to request approval. |
| Did the request reach the app? | Enable **Capture recent print requests** on the **Prints** page, print again, and check **Recent prints**. |

**Platform tips**

- **macOS:** Allow RawLabelPrint under **System Settings → Privacy & Security → Local Network** if discovery or TCP to the printer fails.
- **Windows:** Allow the app through Windows Firewall (private networks) so printer search works.
- **USB:** Run **Search Zebra printers** after plugging in; the printer must appear as a CDC/ACM (serial/COM) device.

## 5. Install updates

On Apple Silicon Macs, drag the app from the DMG into **Applications** for the first installation and launch it there. On these Macs, Windows (NSIS) and Linux (AppImage), the app downloads and verifies updates in the background. Save your work and choose **Restart to update**. If installation fails, choose **Retry and restart** in the overview.

For Linux DEB and other installations without automatic downloads, open the release page from the update notice and install the new package manually.

Still stuck? Ask your IT contact, or see the project README for technical detail.
