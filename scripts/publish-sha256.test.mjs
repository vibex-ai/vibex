#!/usr/bin/env node
// Regression tests for streaming SHA-256 and fetch timeouts in
// scripts/publish-aur.mjs and scripts/publish-nix.mjs (#55).
//
// Usage: node --test scripts/publish-sha256.test.mjs

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { sha256File as aurSha256File, sha256Url as aurSha256Url } from "./publish-aur.mjs";
import { sha256SriFile as nixSha256SriFile, sha256Url as nixSha256Url } from "./publish-nix.mjs";

async function withTestServer(fn) {
  const chunks = [
    Buffer.from("part-one-"),
    Buffer.from("part-two-"),
    Buffer.from("part-three-payload\n")
  ];
  const full = Buffer.concat(chunks);
  const server = createServer((req, res) => {
    if (req.url === "/chunked") {
      res.writeHead(200, { "Content-Type": "application/octet-stream" });
      res.write(chunks[0]);
      setImmediate(() => {
        res.write(chunks[1]);
        setImmediate(() => res.end(chunks[2]));
      });
      return;
    }
    if (req.url === "/exact") {
      res.writeHead(200, {
        "Content-Type": "application/octet-stream",
        "Content-Length": String(full.byteLength)
      });
      res.write(chunks[0]);
      setImmediate(() => res.end(Buffer.concat(chunks.slice(1))));
      return;
    }
    if (req.url === "/stall") {
      res.writeHead(200, { "Content-Type": "application/octet-stream" });
      res.write(chunks[0]);
      return;
    }
    if (req.url === "/truncated") {
      res.writeHead(200, {
        "Content-Type": "application/octet-stream",
        "Content-Length": "256"
      });
      res.write("partial", () => res.socket?.destroy());
      return;
    }
    if (req.url === "/empty") {
      res.writeHead(200, { "Content-Length": "0" });
      res.end();
      return;
    }
    res.writeHead(404);
    res.end();
  });

  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  const baseUrl = `http://127.0.0.1:${port}`;
  try {
    await fn({ baseUrl, full });
  } finally {
    server.closeAllConnections?.();
    await new Promise((resolve) => server.close(resolve));
  }
}

test("publish-aur and publish-nix stream SHA-256 over HTTP without buffering full response", async () => {
  await withTestServer(async ({ baseUrl, full }) => {
    const expectedHex = createHash("sha256").update(full).digest("hex");
    const expectedSri = `sha256-${createHash("sha256").update(full).digest("base64")}`;

    for (const path of ["/chunked", "/exact"]) {
      const aur = await aurSha256Url(`${baseUrl}${path}`, { timeoutMs: 5_000 });
      assert.equal(aur.sha256, expectedHex);
      assert.equal(aur.bytes, full.byteLength);

      const nix = await nixSha256Url(`${baseUrl}${path}`, { timeoutMs: 5_000 });
      assert.equal(nix.sha256, expectedSri);
      assert.equal(nix.bytes, full.byteLength);
    }
  });
});

test("publish-aur and publish-nix enforce fetch timeouts on stalled streams", async () => {
  await withTestServer(async ({ baseUrl }) => {
    for (const fn of [aurSha256Url, nixSha256Url]) {
      await assert.rejects(
        () => fn(`${baseUrl}/stall`, { timeoutMs: 80 }),
        (error) => error?.name === "TimeoutError" || error?.name === "AbortError"
      );
    }
  });
});

test("publish-aur and publish-nix reject empty and truncated Content-Length streams", async () => {
  await withTestServer(async ({ baseUrl }) => {
    for (const fn of [aurSha256Url, nixSha256Url]) {
      await assert.rejects(
        () => fn(`${baseUrl}/empty`, { timeoutMs: 5_000 }),
        /answered with an empty body/u
      );
      await assert.rejects(() => fn(`${baseUrl}/truncated`, { timeoutMs: 5_000 }));
      await assert.rejects(
        () =>
          fn("https://example.invalid/truncated.deb", {
            timeoutMs: 5_000,
            fetchImpl: async () =>
              new Response(
                new ReadableStream({
                  start(controller) {
                    controller.enqueue(new TextEncoder().encode("short"));
                    controller.close();
                  }
                }),
                { status: 200, headers: { "content-length": "50" } }
              )
          }),
        /truncated body: expected 50 bytes, received 5/u
      );
      await assert.rejects(
        () =>
          fn("https://example.invalid/bad-header.deb", {
            timeoutMs: 5_000,
            fetchImpl: async () =>
              new Response("hello", { status: 200, headers: { "content-length": "not-a-number" } })
          }),
        /invalid Content-Length header/u
      );
    }
  });
});

test("publish-aur and publish-nix stream local archive files and reject empty files", async () => {
  const dir = mkdtempSync(join(tmpdir(), "vibex-publish-sha256-"));
  try {
    const payload = Buffer.from("local-deb-payload-bytes\n");
    const sampleFile = join(dir, "sample.deb");
    const emptyFile = join(dir, "empty.deb");
    writeFileSync(sampleFile, payload);
    writeFileSync(emptyFile, "");

    assert.equal(
      await aurSha256File(sampleFile),
      createHash("sha256").update(payload).digest("hex")
    );
    assert.equal(
      await nixSha256SriFile(sampleFile),
      `sha256-${createHash("sha256").update(payload).digest("base64")}`
    );

    await assert.rejects(() => aurSha256File(emptyFile), /is empty/u);
    await assert.rejects(() => nixSha256SriFile(emptyFile), /is empty/u);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
