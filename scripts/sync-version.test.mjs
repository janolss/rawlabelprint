import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import test from "node:test";

const { version } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url)));

function checkTag(...args) {
  return spawnSync(process.execPath, ["sync-version.mjs", "--check", "--tag", ...args], {
    cwd: new URL(".", import.meta.url),
    encoding: "utf8",
  });
}

test("accepts the exact project tag", () => {
  const result = checkTag(`v${version}`);
  assert.equal(result.status, 0, result.stderr);
});

test("rejects mismatched, unprefixed and missing tags", () => {
  for (const args of [[`v${version}-other`], [version], []]) {
    const result = checkTag(...args);
    assert.equal(result.status, 1);
    assert.match(result.stderr, /Expected release tag/);
  }
});
