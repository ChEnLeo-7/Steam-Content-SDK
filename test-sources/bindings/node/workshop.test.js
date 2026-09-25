"use strict";

const assert = require("node:assert/strict");
const path = require("node:path");
const test = require("node:test");

const bindingPath = path.resolve(__dirname, "../../../bindings/node");
const {
  CAPABILITIES,
  EngineInfo,
  FEATURES,
  STATUS,
  SteamContentEngine,
  WORKSHOP_AUTHORIZATIONS,
  WORKSHOP_COMMENT_FIELDS,
  WORKSHOP_COMMENT_SORTS,
  WORKSHOP_CONTENT_TYPES,
  WORKSHOP_FIELD_STATES,
  WORKSHOP_IDENTITY_FIELDS,
  WORKSHOP_ITEM_FIELDS,
  WORKSHOP_OPERATIONS,
  WORKSHOP_PERSONAL_LISTS,
  WORKSHOP_RESOLVE_STAGES,
  WORKSHOP_SORTS,
  WORKSHOP_SOURCES,
  WORKSHOP_TEXT_FIELDS,
  WORKSHOP_TREND_WINDOWS,
  WORKSHOP_VISIBILITIES,
  WorkshopCapabilities,
  WorkshopPage,
  WorkshopResult,
} = require(bindingPath);

const UNKNOWN_HANDLE = 0xfffffffffffffff0n;

function nativeAddon() {
  // The test runner always points the environment at the freshly built addon; requiring the same
  // resolved path reuses the module `loadNative` loaded, so no second module instance is created.
  return require(process.env.SC_CONTENT_NODE_ADDON);
}

/** A settings-less engine has no session, so it installs no Workshop provider. */
function bareEngine(native) {
  return native.engineCreate(8);
}

/** Asserts an object's values are one contiguous run starting at `start`. */
function contiguous(object, start, count) {
  const values = Object.values(object);
  assert.equal(values.length, count);
  values.forEach((value, index) => assert.equal(value, start + index));
}

test("the Workshop ordinal spaces are contiguous, append-only, and frozen", () => {
  contiguous(WORKSHOP_FIELD_STATES, 1, 4);
  contiguous(WORKSHOP_SOURCES, 0, 5);
  contiguous(WORKSHOP_AUTHORIZATIONS, 0, 4);
  // `VIEWS = 17` was appended after `UPDATED_AT`; this count is the frozen table, so it moves with an
  // addition (ADR 0024) rather than tracking the item model by hand.
  contiguous(WORKSHOP_ITEM_FIELDS, 1, 17);
  contiguous(WORKSHOP_TEXT_FIELDS, 1, 3);
  contiguous(WORKSHOP_COMMENT_FIELDS, 1, 6);
  // `TOTAL_VOTES = 7`, `FRIENDS_FAVORITED = 8`, and `FRIENDS_CREATED = 9` were appended per ADR 0033.
  contiguous(WORKSHOP_SORTS, 1, 9);
  contiguous(WORKSHOP_TREND_WINDOWS, 0, 6);
  contiguous(WORKSHOP_PERSONAL_LISTS, 1, 4);
  contiguous(WORKSHOP_COMMENT_SORTS, 1, 2);
  contiguous(WORKSHOP_CONTENT_TYPES, 1, 9);
  contiguous(WORKSHOP_VISIBILITIES, 1, 5);
  // The resolution stages mirror the core's `ContentResolutionStage` from one, with `RESOLVED` as the zero
  // outside that run: zero is what an unwritten response holds, not a claim that a resolution happened.
  assert.equal(WORKSHOP_RESOLVE_STAGES.RESOLVED, 0);
  contiguous(
    Object.fromEntries(Object.entries(WORKSHOP_RESOLVE_STAGES).filter(([key]) => key !== "RESOLVED")),
    1,
    12,
  );
  contiguous(WORKSHOP_IDENTITY_FIELDS, 1, 3);

  // The operation and capability spaces are one bit each, in declaration order.
  Object.values(WORKSHOP_OPERATIONS).forEach((bit, index) => assert.equal(bit, 1 << index));
  // Eight Workshop-era calls plus `POST_COMMENT` (ADR 0033).
  assert.equal(Object.values(WORKSHOP_OPERATIONS).length, 9);
  assert.equal(WORKSHOP_OPERATIONS.RESOLVE, 1 << 7);
  Object.values(CAPABILITIES).forEach((bit, index) => assert.equal(bit, 1 << index));
  // Seven Workshop-era families plus the player bit the player family adds.
  assert.equal(Object.values(CAPABILITIES).length, 8);
  Object.values(FEATURES).forEach((bit, index) => assert.equal(bit, 1 << index));
  assert.equal(Object.values(FEATURES).length, 3);

  // A comment page and a summary page use different field vocabularies: the same number names a
  // different row in each, so the spaces are not aliases of one another.
  assert.equal(WORKSHOP_ITEM_FIELDS.ITEM, 1);
  assert.equal(WORKSHOP_COMMENT_FIELDS.ID, 1);
  assert.equal(WORKSHOP_COMMENT_FIELDS.BODY, 4);
  assert.equal(WORKSHOP_TEXT_FIELDS.TITLE, 1);

  for (const object of [
    WORKSHOP_FIELD_STATES,
    WORKSHOP_SOURCES,
    WORKSHOP_AUTHORIZATIONS,
    WORKSHOP_ITEM_FIELDS,
    WORKSHOP_TEXT_FIELDS,
    WORKSHOP_COMMENT_FIELDS,
    WORKSHOP_SORTS,
    WORKSHOP_TREND_WINDOWS,
    WORKSHOP_PERSONAL_LISTS,
    WORKSHOP_COMMENT_SORTS,
    WORKSHOP_CONTENT_TYPES,
    WORKSHOP_VISIBILITIES,
    WORKSHOP_RESOLVE_STAGES,
    WORKSHOP_IDENTITY_FIELDS,
    WORKSHOP_OPERATIONS,
    CAPABILITIES,
    FEATURES,
  ]) {
    assert.ok(Object.isFrozen(object));
  }
});

test("engine info reports the ABI, state, features, and capabilities", async () => {
  const engine = await SteamContentEngine.create({ eventCapacity: 8 });
  const info = engine.info();
  assert.ok(info instanceof EngineInfo);
  assert.equal(info.abiMajor, 0);
  assert.equal(typeof info.abiMinor, "number");
  assert.equal(info.state, 0);
  assert.equal(typeof info.features, "bigint");
  assert.equal(typeof info.capabilities, "bigint");

  // The ABI provides its primitives; the engine offers only the families it was built with, so a host
  // gates on the capability mask instead of assuming.
  assert.equal(info.provides(FEATURES.CHUNK_PRIMITIVES), true);
  assert.equal(info.provides(FEATURES.STRUCT_SIZE_VALIDATION), true);
  assert.equal(info.provides(FEATURES.CAPABILITY_QUERY), true);
  assert.equal(info.supports(CAPABILITIES.TASK_HANDLES), true);
  assert.equal(info.supports(CAPABILITIES.PREVIEW_STREAM), true);
  assert.equal(info.supports(CAPABILITIES.SESSION), false);
  assert.equal(info.supports(CAPABILITIES.RESOLUTION), false);
  assert.equal(info.supports(CAPABILITIES.DOWNLOAD_CONTROL), false);
  assert.equal(info.supports(CAPABILITIES.RANGE_STREAM), false);
  assert.equal(info.supports(CAPABILITIES.WORKSHOP), false);
  // The helper takes the bigint form of the same mask, since a host may hold either.
  assert.equal(info.supports(BigInt(CAPABILITIES.SESSION)), false);
  assert.equal(info.provides(BigInt(FEATURES.CAPABILITY_QUERY)), true);
  assert.throws(() => info.supports("workshop"), TypeError);

  engine.start();
  assert.equal(engine.info().state, 1);
  engine.close();
  assert.throws(() => engine.info(), { code: "CLOSED", status: STATUS.CLOSED });
});

test("the negotiation report intersects the provider and ABI masks", () => {
  // DETAILS is both; AUTHOR_ITEMS is the provider's alone; SEARCH is the ABI's alone.
  const report = new WorkshopCapabilities(0b101n, 0b011n, 0b111n);
  assert.equal(report.provider, 0b101n);
  assert.equal(report.abi, 0b011n);
  assert.equal(report.known, 0b111n);

  assert.equal(report.providerSupports(WORKSHOP_OPERATIONS.DETAILS), true);
  assert.equal(report.abiSupports(WORKSHOP_OPERATIONS.DETAILS), true);
  assert.equal(report.supports(WORKSHOP_OPERATIONS.DETAILS), true);

  assert.equal(report.providerSupports(WORKSHOP_OPERATIONS.AUTHOR_ITEMS), true);
  assert.equal(report.abiSupports(WORKSHOP_OPERATIONS.AUTHOR_ITEMS), false);
  assert.equal(report.supports(WORKSHOP_OPERATIONS.AUTHOR_ITEMS), false);

  assert.equal(report.providerSupports(WORKSHOP_OPERATIONS.SEARCH), false);
  assert.equal(report.abiSupports(WORKSHOP_OPERATIONS.SEARCH), true);
  assert.equal(report.supports(WORKSHOP_OPERATIONS.SEARCH), false);

  assert.throws(() => report.supports("details"), TypeError);
  assert.throws(() => report.supports(-1), RangeError);
});

test("an engine without a Workshop provider reports UNSUPPORTED for every entry point", async () => {
  const engine = await SteamContentEngine.create({ eventCapacity: 8 });
  const unsupported = { code: "UNSUPPORTED", status: STATUS.UNSUPPORTED };
  assert.throws(() => engine.workshopCapabilities(), unsupported);
  assert.throws(() => engine.setSubscribed(1, 2, true), unsupported);
  assert.throws(() => engine.setFavorited(1, 2, false), unsupported);
  assert.throws(() => engine.openWorkshopItem({ itemId: 1 }), unsupported);
  assert.throws(() => engine.workshopSearch({ pageSize: 10 }), unsupported);
  assert.throws(() => engine.workshopAuthorItems({ authorId: 1, pageSize: 10 }), unsupported);
  assert.throws(
    () =>
      engine.workshopPersonalItems({
        accountId: 1,
        list: WORKSHOP_PERSONAL_LISTS.PUBLISHED,
        pageSize: 10,
      }),
    unsupported,
  );
  assert.throws(() => engine.workshopComments({ itemId: 1, pageSize: 10 }), unsupported);
  // Resolution needs the item's details and the session's product-info read, so an engine with no Workshop
  // provider refuses at the first stage rather than answering with a zero identity.
  assert.throws(() => engine.resolveWorkshop(1), unsupported);

  // The JS defaults for sort, trend window, and offset must reach the ABI as valid vocabulary; if the
  // surface sent a zero sort the ABI would answer INVALID_ARGUMENT instead of UNSUPPORTED.
  assert.throws(() => engine.workshopSearch({ pageSize: 10, contentTypes: [WORKSHOP_CONTENT_TYPES.ITEM] }), unsupported);
  assert.throws(() => engine.workshopSearch({ pageSize: 10, queryText: "wallpaper", tags: ["4k"] }), unsupported);

  engine.close();
  assert.throws(() => engine.workshopCapabilities(), { code: "CLOSED", status: STATUS.CLOSED });
  assert.throws(() => engine.workshopSearch({ pageSize: 10 }), { code: "CLOSED" });
  assert.throws(() => engine.resolveWorkshop(1), { code: "CLOSED" });
});

test("the JS request shapes validate types and required fields before the native call", async () => {
  const engine = await SteamContentEngine.create({ eventCapacity: 8 });
  assert.throws(() => engine.workshopSearch(null), TypeError);
  assert.throws(() => engine.workshopSearch("not a request"), TypeError);
  assert.throws(() => engine.openWorkshopItem({}), RangeError);
  assert.throws(() => engine.openWorkshopItem(null), TypeError);
  assert.throws(() => engine.workshopAuthorItems({ pageSize: 10 }), RangeError);
  assert.throws(() => engine.workshopComments({ pageSize: 10 }), RangeError);
  assert.throws(() => engine.workshopPersonalItems({ pageSize: 10 }), RangeError);
  assert.throws(() => engine.setSubscribed(1, 2, "yes"), TypeError);
  assert.throws(() => engine.setFavorited(1, 2, 1), TypeError);
  assert.throws(() => engine.setSubscribed(-1, 2, true), RangeError);
  // The resolution takes an item id and nothing else, so a missing, negative, or non-integer one is named
  // before the native call rather than becoming a zero item the ABI would refuse.
  assert.throws(() => engine.resolveWorkshop(undefined), RangeError);
  assert.throws(() => engine.resolveWorkshop(-1), RangeError);
  assert.throws(() => engine.resolveWorkshop(1.5), RangeError);
  assert.throws(() => engine.resolveWorkshop("1"), RangeError);
  // An explicit zero sort is a caller error rather than a substituted ordering.
  assert.throws(() => engine.workshopSearch({ pageSize: 10, sort: 0 }), {
    code: "INVALID_ARGUMENT",
    status: STATUS.INVALID_ARGUMENT,
  });
  engine.close();
});

test("Workshop results and pages refuse reads after close", () => {
  const native = nativeAddon();
  const result = new WorkshopResult(native, 0n);
  assert.throws(() => result.field(WORKSHOP_ITEM_FIELDS.ITEM), {
    code: "CLOSED",
    status: STATUS.CLOSED,
  });
  assert.throws(() => result.text(WORKSHOP_TEXT_FIELDS.TITLE), { code: "CLOSED" });
  result.close();
  result.close();

  const summary = new WorkshopPage(native, 0n, false);
  assert.throws(() => summary.size(), { code: "CLOSED" });
  assert.throws(() => summary.state(), { code: "CLOSED" });
  assert.throws(() => summary.field(0, WORKSHOP_ITEM_FIELDS.ITEM), { code: "CLOSED" });
  assert.throws(() => summary.text(0, WORKSHOP_TEXT_FIELDS.TITLE), { code: "CLOSED" });
  summary.close();
  summary.close();

  const comments = new WorkshopPage(native, 0n, true);
  assert.throws(() => comments.field(0, WORKSHOP_COMMENT_FIELDS.BODY), { code: "CLOSED" });
  comments.close();
});

test("the native Workshop entry points map an unknown handle to INVALID_HANDLE", () => {
  const native = nativeAddon();
  const invalid = { code: "INVALID_HANDLE", status: STATUS.INVALID_HANDLE };
  assert.throws(() => native.engineInfo(UNKNOWN_HANDLE), invalid);
  assert.throws(() => native.workshopCapabilities(UNKNOWN_HANDLE), invalid);
  assert.throws(() => native.workshopSetSubscribed(UNKNOWN_HANDLE, 1n, 2n, true), invalid);
  assert.throws(() => native.workshopSetFavorited(UNKNOWN_HANDLE, 1n, 2n, true), invalid);
  assert.throws(() => native.workshopDetails(UNKNOWN_HANDLE, 1n), invalid);
  assert.throws(() => native.workshopResolve(UNKNOWN_HANDLE, 1n), invalid);
  assert.throws(() => native.workshopFieldRead(UNKNOWN_HANDLE, WORKSHOP_ITEM_FIELDS.ITEM), invalid);
  assert.throws(() => native.workshopTextCopy(UNKNOWN_HANDLE, WORKSHOP_TEXT_FIELDS.TITLE), invalid);
  assert.throws(() => native.workshopSearch(UNKNOWN_HANDLE, { pageSize: 1, sort: 1 }), invalid);
  assert.throws(() => native.workshopAuthorItems(UNKNOWN_HANDLE, { authorId: 1n, pageSize: 1 }), invalid);
  assert.throws(
    () => native.workshopPersonalItems(UNKNOWN_HANDLE, { accountId: 1n, list: 1, pageSize: 1 }),
    invalid,
  );
  assert.throws(() => native.workshopComments(UNKNOWN_HANDLE, { itemId: 1n, sort: 1, pageSize: 1 }), invalid);
  assert.throws(() => native.workshopPageSize(UNKNOWN_HANDLE), invalid);
  assert.throws(() => native.workshopPageState(UNKNOWN_HANDLE), invalid);
  assert.throws(() => native.workshopPageField(UNKNOWN_HANDLE, 0, WORKSHOP_ITEM_FIELDS.ITEM), invalid);
  assert.throws(() => native.workshopPageText(UNKNOWN_HANDLE, 0, WORKSHOP_TEXT_FIELDS.TITLE), invalid);
  assert.throws(() => native.workshopPageCommentField(UNKNOWN_HANDLE, 0, WORKSHOP_COMMENT_FIELDS.ID), invalid);
  assert.throws(() => native.workshopPageCommentText(UNKNOWN_HANDLE, 0, WORKSHOP_COMMENT_FIELDS.BODY), invalid);
  assert.throws(() => native.workshopResultRelease(UNKNOWN_HANDLE), invalid);
  assert.throws(() => native.workshopPageRelease(UNKNOWN_HANDLE), invalid);
});

test("an undefined Workshop ordinal is a caller error before any handle is consulted", () => {
  const native = nativeAddon();
  // The two text copies validate the ordinal before the handle, so an undefined number is named as an
  // argument error here even though the handle is also unknown. The field reads check the handle first,
  // so an undefined ordinal is only observable against a real result, which needs a provider.
  const invalid = { code: "INVALID_ARGUMENT", status: STATUS.INVALID_ARGUMENT };
  assert.throws(() => native.workshopTextCopy(UNKNOWN_HANDLE, 0), invalid);
  assert.throws(() => native.workshopTextCopy(UNKNOWN_HANDLE, 99), invalid);
  assert.throws(() => native.workshopPageCommentText(UNKNOWN_HANDLE, 0, 0), invalid);
  assert.throws(() => native.workshopPageCommentText(UNKNOWN_HANDLE, 0, 99), invalid);
});

test("the native Workshop request marshalling reaches the ABI's own validation", () => {
  const native = nativeAddon();
  const engine = bareEngine(native);
  try {
    const invalid = { code: "INVALID_ARGUMENT", status: STATUS.INVALID_ARGUMENT };
    const unsupported = { code: "UNSUPPORTED", status: STATUS.UNSUPPORTED };

    // The request is validated before the provider is consulted, so each of these names the field that
    // was wrong rather than the absent provider.
    assert.throws(() => native.workshopSearch(engine, {}), invalid);
    assert.throws(() => native.workshopSearch(engine, { pageSize: 1 }), invalid);
    assert.throws(() => native.workshopSearch(engine, { pageSize: 1, sort: 99 }), invalid);
    assert.throws(
      () => native.workshopSearch(engine, { pageSize: 1, sort: 1, contentTypes: [99] }),
      invalid,
    );
    // A well-formed request reaches the missing provider; the trend window this release cannot express
    // is refused as UNSUPPORTED rather than answered as a different query.
    assert.throws(() => native.workshopSearch(engine, { pageSize: 1, sort: 1 }), unsupported);
    assert.throws(
      () =>
        native.workshopSearch(engine, {
          pageSize: 1,
          sort: 1,
          trendWindow: WORKSHOP_TREND_WINDOWS.DAY,
        }),
      unsupported,
    );
    assert.throws(
      () =>
        native.workshopSearch(engine, {
          appId: 480,
          pageSize: 25,
          sort: WORKSHOP_SORTS.MOST_POPULAR,
          trendWindow: WORKSHOP_TREND_WINDOWS.DEFAULT,
          pageOffset: 50,
          queryText: "wallpaper",
          contentTypes: [WORKSHOP_CONTENT_TYPES.ITEM, WORKSHOP_CONTENT_TYPES.ARTWORK],
          tags: ["anime", "4k"],
        }),
      unsupported,
    );

    assert.throws(() => native.workshopAuthorItems(engine, { authorId: 0n, pageSize: 1 }), invalid);
    assert.throws(() => native.workshopAuthorItems(engine, { authorId: 1n, pageSize: 0 }), invalid);
    assert.throws(
      () => native.workshopAuthorItems(engine, { authorId: 1n, pageSize: 1, contentTypes: [99] }),
      invalid,
    );
    assert.throws(() => native.workshopAuthorItems(engine, { authorId: 1n, pageSize: 1 }), unsupported);

    assert.throws(
      () => native.workshopPersonalItems(engine, { accountId: 0n, list: 1, pageSize: 1 }),
      invalid,
    );
    assert.throws(
      () => native.workshopPersonalItems(engine, { accountId: 1n, list: 0, pageSize: 1 }),
      invalid,
    );
    assert.throws(
      () => native.workshopPersonalItems(engine, { accountId: 1n, list: 99, pageSize: 1 }),
      invalid,
    );
    assert.throws(
      () => native.workshopPersonalItems(engine, { accountId: 1n, list: 1, pageSize: 1 }),
      unsupported,
    );

    assert.throws(() => native.workshopComments(engine, { itemId: 0n, sort: 1, pageSize: 1 }), invalid);
    assert.throws(() => native.workshopComments(engine, { itemId: 1n, sort: 0, pageSize: 1 }), invalid);
    assert.throws(() => native.workshopComments(engine, { itemId: 1n, sort: 99, pageSize: 1 }), invalid);
    assert.throws(() => native.workshopComments(engine, { itemId: 1n, sort: 1, pageSize: 1 }), unsupported);

    // Mutations and details validate identity before the provider.
    assert.throws(() => native.workshopDetails(engine, 0n), invalid);
    assert.throws(() => native.workshopSetSubscribed(engine, 0n, 2n, true), invalid);
    assert.throws(() => native.workshopSetSubscribed(engine, 1n, 0n, true), invalid);
    assert.throws(() => native.workshopSetFavorited(engine, 0n, 2n, false), invalid);
    assert.throws(() => native.workshopDetails(engine, 1n), unsupported);
    assert.throws(() => native.workshopSetSubscribed(engine, 1n, 2n, true), unsupported);
    assert.throws(() => native.workshopSetFavorited(engine, 1n, 2n, false), unsupported);

    // Resolution validates the item before the provider, then refuses without one rather than answering a
    // zero identity.
    assert.throws(() => native.workshopResolve(engine, 0n), invalid);
    assert.throws(() => native.workshopResolve(engine, 1n), unsupported);
  } finally {
    assert.equal(native.engineRelease(engine), undefined);
  }
});

test("the native Workshop marshaller rejects wrong types and short arguments", () => {
  const native = nativeAddon();
  const engine = bareEngine(native);
  try {
    assert.throws(() => native.workshopSearch(engine, "not a request"), TypeError);
    assert.throws(() => native.workshopSearch(engine, { pageSize: 1, sort: 1, contentTypes: 42 }), TypeError);
    assert.throws(() => native.workshopSearch(engine, { pageSize: 1, sort: 1, tags: [42] }), TypeError);
    assert.throws(() => native.workshopSearch(engine, { pageSize: 1, sort: 1, queryText: 42 }), TypeError);
    assert.throws(() => native.workshopSearch(engine, { pageSize: 1, sort: 1, appId: -1 }), RangeError);
    assert.throws(() => native.workshopSearch(engine, { pageSize: 1.5, sort: 1 }), RangeError);
    assert.throws(() => native.workshopAuthorItems(engine, { authorId: 1, pageSize: 1 }), TypeError);
    assert.throws(() => native.workshopPersonalItems(engine, { accountId: 1, list: 1, pageSize: 1 }), TypeError);
    assert.throws(() => native.workshopComments(engine, { itemId: 1, sort: 1, pageSize: 1 }), TypeError);
    assert.throws(() => native.workshopSetSubscribed(engine, 1n, 2n, 1), TypeError);
    assert.throws(() => native.workshopResolve(engine, 1), TypeError);

    // Short and empty argument lists never reach the C ABI.
    assert.throws(() => native.engineInfo(), TypeError);
    assert.throws(() => native.workshopCapabilities(), TypeError);
    assert.throws(() => native.workshopDetails(engine), TypeError);
    assert.throws(() => native.workshopResolve(engine), TypeError);
    assert.throws(() => native.workshopFieldRead(engine), TypeError);
    assert.throws(() => native.workshopTextCopy(engine), TypeError);
    assert.throws(() => native.workshopSetSubscribed(engine, 1n, 2n), TypeError);
    assert.throws(() => native.workshopSearch(engine), TypeError);
    assert.throws(() => native.workshopAuthorItems(engine), TypeError);
    assert.throws(() => native.workshopPersonalItems(engine), TypeError);
    assert.throws(() => native.workshopComments(engine), TypeError);
    assert.throws(() => native.workshopPageSize(), TypeError);
    assert.throws(() => native.workshopPageState(), TypeError);
    assert.throws(() => native.workshopPageField(engine, 0), TypeError);
    assert.throws(() => native.workshopPageText(engine, 0), TypeError);
    assert.throws(() => native.workshopPageCommentField(engine, 0), TypeError);
    assert.throws(() => native.workshopPageCommentText(engine, 0), TypeError);
  } finally {
    assert.equal(native.engineRelease(engine), undefined);
  }
});
