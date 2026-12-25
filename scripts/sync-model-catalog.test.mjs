#!/usr/bin/env node
// Tests for scripts/sync-model-catalog.mjs atomic write hardening (#286).
//
// Usage: node --test scripts/sync-model-catalog.test.mjs

import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import process from "node:process";
import test from "node:test";

import { fetchCatalogueJson, writeFileAtomic } from "./sync-model-catalog.mjs";

function makeTempDir(t) {
  const tempRoot =
    process.env.TMPDIR?.trim() ||
    (process.env.HOME?.trim() ? join(process.env.HOME.trim(), "tmp") : tmpdir());
  mkdirSync(tempRoot, { recursive: true });
  const dir = mkdtempSync(join(tempRoot, "vibex-sync-model-catalog-test-"));
  t.after(() => {
    rmSync(dir, { recursive: true, force: true });
  });
  return dir;
}

test("writeFileAtomic writes and replaces target files cleanly with zero leftover temps", (t) => {
  const dir = makeTempDir(t);
  const target = join(dir, "models-dev-bundled.json");

  writeFileAtomic(target, '{"v":1}\n');
  assert.equal(readFileSync(target, "utf8"), '{"v":1}\n');
  assert.deepEqual(readdirSync(dir), ["models-dev-bundled.json"]);

  writeFileAtomic(target, '{"v":2}\n');
  assert.equal(readFileSync(target, "utf8"), '{"v":2}\n');
  assert.deepEqual(readdirSync(dir), ["models-dev-bundled.json"]);
});

test("writeFileAtomic refuses to overwrite an existing directory without leaving temp files", (t) => {
  const dir = makeTempDir(t);
  const targetDir = join(dir, "models-dev-bundled.json");
  mkdirSync(targetDir);

  assert.throws(
    () => writeFileAtomic(targetDir, '{"v":1}\n'),
    /refusing to overwrite directory/
  );
  assert.deepEqual(readdirSync(dir), ["models-dev-bundled.json"]);
});

test("fetchCatalogueJson streams valid JSON within maxBytes", async () => {
  const payload = await fetchCatalogueJson("https://models.dev/api.json", {
    maxBytes: 1024,
    fetchImpl: async () =>
      new Response(
        new ReadableStream({
          start(controller) {
            controller.enqueue(new TextEncoder().encode('{"openai":'));
            controller.enqueue(new TextEncoder().encode('{"name":"OpenAI","models":{}}}'));
            controller.close();
          },
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      ),
  });
  assert.deepEqual(payload, { openai: { name: "OpenAI", models: {} } });
});

test("fetchCatalogueJson rejects oversized Content-Length and cancels response.body", async () => {
  let cancelled = false;
  await assert.rejects(
    () =>
      fetchCatalogueJson("https://models.dev/api.json", {
        maxBytes: 32,
        fetchImpl: async () =>
          new Response(
            new ReadableStream({
              cancel() {
                cancelled = true;
              },
            }),
            { status: 200, headers: { "content-length": "64" } },
          ),
      }),
    /Content-Length 64 exceeds maximum allowed 32 bytes/,
  );
  assert.equal(cancelled, true);
});

test("fetchCatalogueJson rejects oversized chunked bodies and cancels stream early", async () => {
  let cancelled = false;
  let pulls = 0;
  await assert.rejects(
    () =>
      fetchCatalogueJson("https://models.dev/api.json", {
        maxBytes: 24,
        fetchImpl: async () =>
          new Response(
            new ReadableStream({
              pull(controller) {
                pulls += 1;
                controller.enqueue(new Uint8Array(16).fill(0x20));
              },
              cancel() {
                cancelled = true;
              },
            }),
            { status: 200 },
          ),
      }),
    /body exceeded maximum allowed 24 bytes/,
  );
  assert.equal(cancelled, true);
  assert.ok(pulls <= 3, `expected early cancellation, saw ${pulls} pulls`);
});

test("fetchCatalogueJson rejects https->http redirect downgrade and cancels non-OK bodies", async () => {
  let downgradeCancelled = false;
  await assert.rejects(
    () =>
      fetchCatalogueJson("https://models.dev/api.json", {
        fetchImpl: async () => ({
          ok: true,
          status: 200,
          url: "http://models.dev/api.json",
          headers: new Headers(),
          body: new ReadableStream({
            cancel() {
              downgradeCancelled = true;
            },
          }),
        }),
      }),
    /non-HTTPS URL/,
  );
  assert.equal(downgradeCancelled, true);

  let errorCancelled = false;
  await assert.rejects(
    () =>
      fetchCatalogueJson("https://models.dev/api.json", {
        fetchImpl: async () =>
          new Response(
            new ReadableStream({
              cancel() {
                errorCancelled = true;
              },
            }),
            { status: 503 },
          ),
      }),
    /models\.dev answered 503/,
  );
  assert.equal(errorCancelled, true);
});
