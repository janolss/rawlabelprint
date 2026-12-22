import assert from "node:assert/strict";
import test from "node:test";
import { loadIndependently } from "./load.ts";
import { PrinterStatusTracker } from "./printer-status.ts";
import { ResponseOrder } from "./response-order.ts";
import type { PrinterInfo, UiPrinterStatus } from "./types.ts";

function printer(address: string): PrinterInfo {
  return { name: address, model: "ZD421", address, printPort: 9100, configPort: 80 };
}

interface Deferred<T> {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (error: unknown) => void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const flush = () => new Promise((resolve) => setImmediate(resolve));

/** A tracker whose checks wait until the test answers them. */
function trackerWithManualChecks(options: { concurrency?: number; now?: () => number } = {}) {
  const calls: { address: string; reply: Deferred<UiPrinterStatus> }[] = [];
  const changes: string[] = [];
  const tracker = new PrinterStatusTracker({
    check: (p) => {
      const reply = deferred<UiPrinterStatus>();
      calls.push({ address: p.address, reply });
      return reply.promise;
    },
    onChange: (address) => changes.push(address),
    concurrency: options.concurrency ?? 2,
    debounceMs: 30_000,
    now: options.now,
  });
  return { tracker, calls, changes };
}

test("loadIndependently finishes fast loaders while a slow one is pending", async () => {
  const slow = deferred<void>();
  const done: string[] = [];
  const loading = loadIndependently(
    {
      printers: () => slow.promise.then(() => void done.push("printers")),
      websites: async () => void done.push("websites"),
      log: async () => void done.push("log"),
      updates: async () => void done.push("updates"),
    },
    () => assert.fail("no loader should fail")
  );
  await flush();
  assert.deepEqual(done, ["websites", "log", "updates"]);
  slow.resolve();
  await loading;
  assert.deepEqual(done, ["websites", "log", "updates", "printers"]);
});

test("loadIndependently reports a failing loader and still runs the others", async () => {
  const done: string[] = [];
  const errors: [string, unknown][] = [];
  await loadIndependently(
    {
      updates: async () => {
        throw new Error("offline");
      },
      websites: async () => void done.push("websites"),
      log: async () => void done.push("log"),
    },
    (name, error) => errors.push([name, error])
  );
  assert.deepEqual(done, ["websites", "log"]);
  assert.equal(errors.length, 1);
  assert.equal(errors[0][0], "updates");
});

test("status tracker shows checking, then the reply", async () => {
  const { tracker, calls } = trackerWithManualChecks();
  const refreshing = tracker.refreshAll([printer("a")]);
  assert.deepEqual(tracker.get("a"), { kind: "checking" });
  calls[0].reply.resolve({ kind: "online" });
  await refreshing;
  assert.deepEqual(tracker.get("a"), { kind: "online" });
});

test("debounced refresh does not start a second check while one is running", async () => {
  const { tracker, calls } = trackerWithManualChecks();
  const first = tracker.refreshAll([printer("a"), printer("b")]);
  await flush();
  // The window gains focus while the first round is still waiting.
  await tracker.refreshAll([printer("a"), printer("b")], true);
  assert.equal(calls.length, 2);
  calls[0].reply.resolve({ kind: "online" });
  calls[1].reply.resolve({ kind: "offline" });
  await first;
  assert.deepEqual(tracker.get("a"), { kind: "online" });
  assert.deepEqual(tracker.get("b"), { kind: "offline" });
});

test("debounced refresh skips recent checks and rechecks stale ones", async () => {
  let now = 1_000;
  const { tracker, calls } = trackerWithManualChecks({ now: () => now });
  const first = tracker.refreshAll([printer("a")]);
  calls[0].reply.resolve({ kind: "online" });
  await first;

  now += 29_999;
  await tracker.refreshAll([printer("a")], true);
  assert.equal(calls.length, 1);

  now += 1;
  const again = tracker.refreshAll([printer("a")], true);
  assert.equal(calls.length, 2);
  calls[1].reply.resolve({ kind: "offline" });
  await again;
  assert.deepEqual(tracker.get("a"), { kind: "offline" });
});

test("an older reply does not replace the result of a newer check", async () => {
  const { tracker, calls } = trackerWithManualChecks();
  const older = tracker.refresh(printer("a"));
  const newer = tracker.refresh(printer("a"));
  calls[1].reply.resolve({ kind: "online" });
  await newer;
  calls[0].reply.resolve({ kind: "offline", detail: "old connection" });
  await older;
  assert.deepEqual(tracker.get("a"), { kind: "online" });
});

test("a failed check is shown as unknown with the error", async () => {
  const { tracker, calls } = trackerWithManualChecks();
  const refreshing = tracker.refresh(printer("a"));
  calls[0].reply.reject("timed out");
  await refreshing;
  assert.deepEqual(tracker.get("a"), { kind: "unknown", detail: "timed out" });
});

test("status checks stay within the concurrency limit", async () => {
  const { tracker, calls } = trackerWithManualChecks({ concurrency: 2 });
  const refreshing = tracker.refreshAll(["a", "b", "c", "d"].map(printer));
  await flush();
  assert.deepEqual(calls.map((c) => c.address), ["a", "b"]);
  calls[0].reply.resolve({ kind: "online" });
  await flush();
  assert.deepEqual(calls.map((c) => c.address), ["a", "b", "c"]);
  calls[1].reply.resolve({ kind: "online" });
  calls[2].reply.resolve({ kind: "online" });
  await flush();
  calls[3].reply.resolve({ kind: "online" });
  await refreshing;
  assert.equal(calls.length, 4);
});

test("a queued check is skipped when a newer check takes over", async () => {
  const { tracker, calls } = trackerWithManualChecks({ concurrency: 1 });
  const round = tracker.refreshAll([printer("a"), printer("b")]);
  await flush();
  // b is still queued when it is rechecked directly.
  const direct = tracker.refresh(printer("b"));
  calls[1].reply.resolve({ kind: "online" });
  await direct;
  calls[0].reply.resolve({ kind: "online" });
  await round;
  assert.deepEqual(calls.map((c) => c.address), ["a", "b"]);
  assert.deepEqual(tracker.get("b"), { kind: "online" });
});

test("replies for removed printers are dropped", async () => {
  const { tracker, calls, changes } = trackerWithManualChecks();
  const refreshing = tracker.refreshAll([printer("a"), printer("b")]);
  tracker.retain(["b"]);
  calls[0].reply.resolve({ kind: "online" });
  calls[1].reply.resolve({ kind: "online" });
  await refreshing;
  assert.equal(tracker.get("a"), undefined);
  assert.deepEqual(tracker.get("b"), { kind: "online" });
  assert.deepEqual(changes, ["a", "b", "b"]);
});

test("response order ignores replies from older reads", () => {
  const order = new ResponseOrder();
  const first = order.begin();
  const second = order.begin();
  assert.equal(order.accept(second), true);
  assert.equal(order.accept(first), false);
});

test("response order keeps a later read when an earlier one failed", () => {
  const order = new ResponseOrder();
  order.begin(); // never answered
  const later = order.begin();
  assert.equal(order.accept(later), true);
});

test("a completed change outranks reads that started before it", () => {
  const order = new ResponseOrder();
  const before = order.begin();
  order.acceptCompleted();
  assert.equal(order.accept(before), false);
  const after = order.begin();
  assert.equal(order.accept(after), true);
});
