"use strict";

const assert = require("node:assert/strict");
const {
  CAPABILITIES,
  FEATURES,
  STATUS,
  SteamContentEngine,
  WORKSHOP_ITEM_FIELDS,
  WORKSHOP_OPERATIONS,
  WORKSHOP_PERSONAL_LISTS,
  WorkshopCapabilities,
} = require("@sc/steam-content");

async function main() {
  const engine = await SteamContentEngine.create({ eventCapacity: 8 });
  engine.start();
  assert.equal(engine.poll(0), null);

  // The negotiation frame reports what this engine actually has, so a host gates on the capability mask
  // before it calls a family rather than discovering an absent provider from a failure.
  const info = engine.info();
  assert.equal(info.abiMajor, 0);
  assert.equal(info.state, 1);
  assert.equal(info.provides(FEATURES.CAPABILITY_QUERY), true);
  assert.equal(info.supports(CAPABILITIES.TASK_HANDLES), true);
  assert.equal(info.supports(CAPABILITIES.WORKSHOP), false);

  // A settings-less engine installs no session provider, so the C ABI answers UNSUPPORTED rather
  // than handing back a session nothing can use.
  assert.throws(() => engine.openSession(), {
    code: "UNSUPPORTED",
    status: STATUS.UNSUPPORTED,
  });

  // The Workshop family is bound, and the same absent provider makes every entry point report
  // UNSUPPORTED rather than an empty report or a zero handle. The request shapes still marshal before
  // the provider check, which is what the defaults on sort and offset let the ABI validate.
  assert.throws(() => engine.workshopCapabilities(), { code: "UNSUPPORTED", status: STATUS.UNSUPPORTED });
  assert.throws(() => engine.setSubscribed(1, 2, true), { code: "UNSUPPORTED" });
  assert.throws(() => engine.setFavorited(1, 2, false), { code: "UNSUPPORTED" });
  assert.throws(() => engine.openWorkshopItem({ itemId: 1 }), { code: "UNSUPPORTED" });
  assert.throws(() => engine.workshopSearch({ pageSize: 10 }), { code: "UNSUPPORTED" });
  assert.throws(() => engine.workshopAuthorItems({ authorId: 1, pageSize: 10 }), { code: "UNSUPPORTED" });
  assert.throws(
    () =>
      engine.workshopPersonalItems({
        accountId: 1,
        list: WORKSHOP_PERSONAL_LISTS.PUBLISHED,
        pageSize: 10,
      }),
    { code: "UNSUPPORTED" },
  );
  assert.throws(() => engine.workshopComments({ itemId: 1, pageSize: 10 }), { code: "UNSUPPORTED" });

  // The negotiation report's intersection is a reading a host can check without a provider.
  const negotiated = new WorkshopCapabilities(
    BigInt(WORKSHOP_OPERATIONS.DETAILS | WORKSHOP_OPERATIONS.AUTHOR_ITEMS),
    BigInt(WORKSHOP_OPERATIONS.DETAILS | WORKSHOP_OPERATIONS.SEARCH),
    BigInt(WORKSHOP_OPERATIONS.DETAILS),
  );
  assert.equal(negotiated.supports(WORKSHOP_OPERATIONS.DETAILS), true);
  assert.equal(negotiated.supports(WORKSHOP_OPERATIONS.SEARCH), false);
  assert.equal(negotiated.supports(WORKSHOP_OPERATIONS.AUTHOR_ITEMS), false);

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
  assert.throws(() => engine.info(), { code: "CLOSED", status: STATUS.CLOSED });

  // The settings path marshals without a network when no session mode is asked for, and its session
  // family is still absent.
  const configured = await SteamContentEngine.createWithSettings({
    eventCapacity: 8,
    cmCandidates: "127.0.0.1:27017",
    cdnProxy: "127.0.0.1:8081",
    cmProxy: "127.0.0.1:8080",
  });
  assert.equal(configured.state, "created");
  assert.equal(configured.info().supports(CAPABILITIES.WORKSHOP), false);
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
  // The Workshop reads share it too, and an undefined ordinal is named as an argument error before the
  // handle is consulted.
  assert.throws(() => native.workshopPageSize(0xfffffffffffffff0n), {
    code: "INVALID_HANDLE",
    status: STATUS.INVALID_HANDLE,
  });
  assert.throws(() => native.workshopTextCopy(0xfffffffffffffff0n, WORKSHOP_ITEM_FIELDS.FAVOURITED + 1), {
    code: "INVALID_ARGUMENT",
    status: STATUS.INVALID_ARGUMENT,
  });

  process.stdout.write("clean Node consumer passed\n");
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
