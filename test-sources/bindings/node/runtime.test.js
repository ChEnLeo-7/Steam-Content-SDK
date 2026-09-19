"use strict";

const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const path = require("node:path");
const test = require("node:test");

const bindingPath = path.resolve(__dirname, "../../../bindings/node");
const { STATUS, SteamContentEngine } = require(bindingPath);

test("ordinary import does not build and create gives a clear missing-prebuild error", () => {
  const script = `
    const { SteamContentEngine } = require(${JSON.stringify(bindingPath)});
    SteamContentEngine.create().then(
      () => process.exit(2),
      error => { console.error(error.message); process.exit(/SC_CONTENT_NODE_ADDON/.test(error.message) ? 0 : 3); }
    );
  `;
  const environment = { ...process.env };
  delete environment.SC_CONTENT_NODE_ADDON;
  const result = spawnSync(process.execPath, ["-e", script], { encoding: "utf8", env: environment });
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stderr, /does not compile or download native code/);
});

test("loads the real addon, resolves create Promise, and has deterministic lifecycle", async () => {
  assert.match(process.env.SC_CONTENT_NODE_ADDON ?? "", /\.node$/);
  const creation = SteamContentEngine.create({ eventCapacity: 8 });
  assert.ok(creation instanceof Promise);
  const engine = await creation;
  assert.equal(engine.state, "created");
  engine.start();
  assert.equal(engine.state, "running");
  assert.equal(engine.poll(0), null);
  engine.close();
  engine.close();
  assert.equal(engine.state, "closed");
  assert.throws(() => engine.start(), { code: "CLOSED", status: STATUS.CLOSED });
});

test("poll and async iterator return actual ABI events", async () => {
  const engine = await SteamContentEngine.create({ eventCapacity: 8 });
  engine.start();
  const firstTask = engine.createTask();
  const created = engine.poll(25);
  assert.deepEqual(created, { kind: 1, id: created.id, value: 0n });
  assert.equal(typeof created.id, "bigint");

  const iterator = engine.events({ pollIntervalMs: 1 });
  firstTask.cancel();
  const cancelled = await iterator.next();
  assert.equal(cancelled.done, false);
  assert.equal(cancelled.value.kind, 2);
  assert.equal(cancelled.value.id, created.id);
  await iterator.return();
  engine.close();
  firstTask.close();
  firstTask.close();
});

test("preview stream reads ranges into caller-owned Buffers and closes idempotently", async () => {
  const engine = await SteamContentEngine.create();
  const stream = engine.createPreviewStream(Buffer.from("abcdef"));
  const destination = Buffer.from("------");
  assert.equal(stream.readAt(1n, destination, 1, 4), 4);
  assert.equal(destination.toString(), "-bcde-");
  assert.equal(stream.readAt(6, destination, 0, destination.length), 0);
  assert.throws(() => stream.readAt(0, destination, 5, 2), RangeError);
  stream.close();
  stream.close();
  assert.throws(() => stream.readAt(0, destination), { code: "CLOSED", status: STATUS.CLOSED });
  engine.close();
});

test("native invalid statuses are surfaced with stable status and code", async () => {
  const engine = await SteamContentEngine.create();
  assert.throws(() => engine.createPreviewStream(Buffer.alloc(16 * 1024 * 1024 + 1)), {
    code: "INVALID_ARGUMENT",
    status: STATUS.INVALID_ARGUMENT,
  });
  engine.close();
});

test("AbortSignal rejects an awaiting event iterator operation", async () => {
  const engine = await SteamContentEngine.create();
  engine.start();
  const controller = new AbortController();
  const pending = engine.events({ pollIntervalMs: 50, signal: controller.signal }).next();
  controller.abort("test cancellation");
  await assert.rejects(pending, { code: "ABORT_ERR", name: "AbortError" });
  engine.close();
});

test("an already-aborted signal rejects engine creation without a native handle", async () => {
  const controller = new AbortController();
  controller.abort();
  await assert.rejects(SteamContentEngine.create({ signal: controller.signal }), {
    code: "ABORT_ERR",
    name: "AbortError",
  });
});
