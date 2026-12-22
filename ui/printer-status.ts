import type { PrinterInfo, UiPrinterStatus } from "./types.ts";

export interface PrinterStatusTrackerOptions {
  check: (printer: PrinterInfo) => Promise<UiPrinterStatus>;
  /** Called when the status shown for an address changes. */
  onChange: (address: string) => void;
  /** Highest number of checks this tracker runs at the same time. */
  concurrency: number;
  /** How long a finished check counts as fresh for debounced refreshes. */
  debounceMs: number;
  now?: () => number;
}

/**
 * Keeps the status shown for each saved printer.
 *
 * Every check gets a token, and its reply is applied only while that token is
 * still the latest one for the address. A slow reply therefore never replaces
 * the result of a newer check, and replies for printers that were removed are
 * dropped. Debounced refreshes skip printers whose check is still running.
 */
export class PrinterStatusTracker {
  private readonly options: PrinterStatusTrackerOptions;
  private readonly now: () => number;
  private readonly statuses = new Map<string, UiPrinterStatus>();
  private readonly checkedAt = new Map<string, number>();
  private readonly running = new Map<string, number>();
  private lastToken = 0;

  constructor(options: PrinterStatusTrackerOptions) {
    this.options = options;
    this.now = options.now ?? Date.now;
  }

  get(address: string): UiPrinterStatus | undefined {
    return this.statuses.get(address);
  }

  all(): ReadonlyMap<string, UiPrinterStatus> {
    return this.statuses;
  }

  /** Forgets addresses that are no longer saved. Their pending replies are ignored. */
  retain(addresses: Iterable<string>): void {
    const keep = new Set(addresses);
    for (const map of [this.statuses, this.checkedAt, this.running]) {
      for (const address of [...map.keys()]) {
        if (!keep.has(address)) map.delete(address);
      }
    }
  }

  /** Checks one printer now and supersedes a check that is already running for it. */
  refresh(printer: PrinterInfo): Promise<void> {
    return this.run(printer, this.start(printer.address));
  }

  /**
   * Checks printers with bounded concurrency. Checks started here supersede
   * running ones. With `respectDebounce`, printers that are being checked or
   * were checked recently are left alone.
   */
  async refreshAll(printers: readonly PrinterInfo[], respectDebounce = false): Promise<void> {
    const now = this.now();
    const due = printers.filter(
      (printer) =>
        !respectDebounce ||
        (!this.running.has(printer.address) &&
          now - (this.checkedAt.get(printer.address) ?? -Infinity) >= this.options.debounceMs)
    );
    const queue = due.map((printer) => ({ printer, token: this.start(printer.address) }));
    let next = 0;
    const workers = Array.from(
      { length: Math.min(this.options.concurrency, queue.length) },
      async () => {
        while (next < queue.length) {
          const { printer, token } = queue[next++];
          // A newer check took over while this one waited for a free slot.
          if (this.running.get(printer.address) !== token) continue;
          await this.run(printer, token);
        }
      }
    );
    await Promise.all(workers);
  }

  private start(address: string): number {
    const token = ++this.lastToken;
    this.running.set(address, token);
    this.statuses.set(address, { kind: "checking" });
    this.options.onChange(address);
    return token;
  }

  private async run(printer: PrinterInfo, token: number): Promise<void> {
    let result: UiPrinterStatus;
    try {
      result = await this.options.check(printer);
    } catch (e) {
      result = { kind: "unknown", detail: String(e) };
    }
    if (this.running.get(printer.address) !== token) return;
    this.running.delete(printer.address);
    this.statuses.set(printer.address, result);
    this.checkedAt.set(printer.address, this.now());
    this.options.onChange(printer.address);
  }
}
