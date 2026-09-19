"use strict";

const assert = require("node:assert/strict");
const { SteamContentEngine } = require("@sc/steam-content");

async function main() {
  const engine = await SteamContentEngine.create({ eventCapacity: 8 });
  engine.start();
  assert.equal(engine.poll(0), null);
  const stream = engine.createPreviewStream(Buffer.from("clean consumer"));
  const output = Buffer.alloc(5);
  assert.equal(stream.readAt(0n, output), 5);
  assert.equal(output.toString(), "clean");
  stream.close();
  engine.close();
  process.stdout.write("clean Node consumer passed\n");
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
