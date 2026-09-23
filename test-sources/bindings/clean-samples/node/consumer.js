"use strict";

const assert = require("node:assert/strict");
const { STATUS, SteamContentEngine } = require("@sc/steam-content");

async function main() {
  const engine = await SteamContentEngine.create({ eventCapacity: 8 });
  engine.start();
  assert.equal(engine.poll(0), null);

  // A settings-less engine installs no session provider, so the C ABI answers UNSUPPORTED rather
  // than handing back a session nothing can use.
  assert.throws(() => engine.openSession(), {
    code: "UNSUPPORTED",
    status: STATUS.UNSUPPORTED,
  });

  const stream = engine.createPreviewStream(Buffer.from("clean consumer"));
  const output = Buffer.alloc(5);
  assert.equal(stream.readAt(0n, output), 5);
  assert.equal(output.toString(), "clean");
  stream.close();

  // The download family and the range stream are bound, and a settings-less engine has no data plane:
  // both report UNSUPPORTED rather than handing back a task or a stream. The destination is a host
  // input, so a non-string value is refused before the native call.
  assert.throws(() => engine.startDownload(7, 8, 9, "wallpapers/12345"), {
    code: "UNSUPPORTED",
    status: STATUS.UNSUPPORTED,
  });
  assert.throws(() => engine.startDownload(7, 8, 9, 42), TypeError);
  assert.throws(() => engine.openRangeStream(7, 8, "movies/clip.bin"), {
    code: "UNSUPPORTED",
    status: STATUS.UNSUPPORTED,
  });
  engine.close();

  // The settings path marshals without a network when no session mode is asked for, and its session
  // family is still absent.
  const configured = await SteamContentEngine.createWithSettings({
    eventCapacity: 8,
    cmCandidates: "127.0.0.1:27017",
    cdnProxy: "127.0.0.1:8081",
    cmProxy: "127.0.0.1:8080",
  });
  assert.equal(configured.state, "created");
  assert.throws(() => configured.openSession(), { code: "UNSUPPORTED" });
  configured.close();

  // A handle the library never issued is reported as invalid rather than dereferenced.
  assert.ok(process.env.SC_CONTENT_NODE_ADDON, "the consumer needs the built addon path");
  const native = require(process.env.SC_CONTENT_NODE_ADDON);
  assert.throws(() => native.sessionState(0xfffffffffffffff0n), {
    code: "INVALID_HANDLE",
    status: STATUS.INVALID_HANDLE,
  });
  // The download family's controls share that handle rule.
  assert.throws(() => native.taskPause(0xfffffffffffffff0n), {
    code: "INVALID_HANDLE",
    status: STATUS.INVALID_HANDLE,
  });

  process.stdout.write("clean Node consumer passed\n");
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
