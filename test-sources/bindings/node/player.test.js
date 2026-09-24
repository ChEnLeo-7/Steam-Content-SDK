"use strict";

const assert = require("node:assert/strict");
const path = require("node:path");
const test = require("node:test");

const bindingPath = path.resolve(__dirname, "../../../bindings/node");
const {
  CAPABILITIES,
  PLAYER_FIELD_STATES,
  PLAYER_PROFILE_FIELDS,
  STATUS,
  SteamContentEngine,
  WORKSHOP_FIELD_STATES,
  PlayerProfiles,
} = require(bindingPath);

const UNKNOWN_HANDLE = 0xfffffffffffffff0n;
/** A synthetic account identity below Steam's individual-account range, so no real account owns it. */
const SYNTHETIC_ACCOUNT = 76561197000000001n;

function nativeAddon() {
  // The test runner always points the environment at the freshly built addon; requiring the same
  // resolved path reuses the module `loadNative` loaded, so no second module instance is created.
  return require(process.env.SC_CONTENT_NODE_ADDON);
}

/** A settings-less engine has no session, so it installs no player plane. */
function bareEngine(native) {
  return native.engineCreate(8);
}

test("the player ordinal spaces are contiguous, append-only, and frozen", () => {
  assert.deepEqual(Object.values(PLAYER_PROFILE_FIELDS), [1, 2, 3]);
  assert.deepEqual(Object.values(PLAYER_FIELD_STATES), [1, 2, 3, 4]);
  assert.ok(Object.isFrozen(PLAYER_PROFILE_FIELDS));
  assert.ok(Object.isFrozen(PLAYER_FIELD_STATES));

  // The presence vocabulary is the frame's own: the player spelling is the same four numbers the
  // Workshop family publishes, so a host translates nothing between the two.
  assert.deepEqual(PLAYER_FIELD_STATES, WORKSHOP_FIELD_STATES);
  assert.equal(PLAYER_FIELD_STATES.VALUE, 1);
  assert.equal(PLAYER_FIELD_STATES.UNKNOWN, 2);
  assert.equal(PLAYER_FIELD_STATES.UNSUPPORTED, 3);
  assert.equal(PLAYER_FIELD_STATES.DENIED, 4);

  // PLAYER is the next capability bit after WORKSHOP, so the mask stays one bit per family.
  assert.equal(CAPABILITIES.PLAYER, 1 << 7);
  assert.equal(CAPABILITIES.PLAYER, 2 * CAPABILITIES.WORKSHOP);
  Object.values(CAPABILITIES).forEach((bit, index) => assert.equal(bit, 1 << index));
  assert.equal(Object.values(CAPABILITIES).length, 8);
});

test("an engine without a player plane reports UNSUPPORTED for both readings", async () => {
  const engine = await SteamContentEngine.create({ eventCapacity: 8 });
  // The bit is clear on this engine, and it is the reading a host gates on.
  assert.equal(engine.info().supports(CAPABILITIES.PLAYER), false);

  const unsupported = { code: "UNSUPPORTED", status: STATUS.UNSUPPORTED };
  assert.throws(() => engine.openPlayerProfiles([SYNTHETIC_ACCOUNT]), unsupported);
  assert.throws(() => engine.playerPlaytime(431960), unsupported);

  engine.close();
  assert.throws(() => engine.openPlayerProfiles([SYNTHETIC_ACCOUNT]), {
    code: "CLOSED",
    status: STATUS.CLOSED,
  });
  assert.throws(() => engine.playerPlaytime(431960), { code: "CLOSED" });
});

test("the JS surface validates account ids and app ids before the native call", async () => {
  const engine = await SteamContentEngine.create({ eventCapacity: 8 });
  // The account list is an array of identities, so a missing or wrong-shaped list is named here.
  assert.throws(() => engine.openPlayerProfiles(null), TypeError);
  assert.throws(() => engine.openPlayerProfiles("76561197000000001"), TypeError);
  assert.throws(() => engine.openPlayerProfiles(undefined), TypeError);
  // Every element is a non-negative safe integer or bigint, converted before the native call.
  assert.throws(() => engine.openPlayerProfiles([-1]), RangeError);
  assert.throws(() => engine.openPlayerProfiles([1.5]), RangeError);
  assert.throws(() => engine.openPlayerProfiles([1, "2"]), RangeError);
  // The playtime App is a single identity and is named the same way.
  assert.throws(() => engine.playerPlaytime(undefined), RangeError);
  assert.throws(() => engine.playerPlaytime(-1), RangeError);
  assert.throws(() => engine.playerPlaytime(1.5), RangeError);
  assert.throws(() => engine.playerPlaytime("431960"), RangeError);
  engine.close();
});

test("player profiles refuse reads after close", () => {
  const native = nativeAddon();
  const profiles = new PlayerProfiles(native, 0n);
  assert.throws(() => profiles.count(), { code: "CLOSED", status: STATUS.CLOSED });
  assert.throws(() => profiles.field(0, PLAYER_PROFILE_FIELDS.PERSONA_NAME), { code: "CLOSED" });
  assert.throws(() => profiles.text(0, PLAYER_PROFILE_FIELDS.PERSONA_NAME), { code: "CLOSED" });
  profiles.close();
  profiles.close();
});

test("the native player entry points map an unknown handle to INVALID_HANDLE", () => {
  const native = nativeAddon();
  const invalid = { code: "INVALID_HANDLE", status: STATUS.INVALID_HANDLE };
  // The handle reads and the release validate the profile handle.
  assert.throws(() => native.playerProfilesCount(UNKNOWN_HANDLE), invalid);
  assert.throws(
    () => native.playerProfileField(UNKNOWN_HANDLE, 0, PLAYER_PROFILE_FIELDS.PERSONA_NAME),
    invalid,
  );
  assert.throws(() => native.playerProfilesRelease(UNKNOWN_HANDLE), invalid);
  // The engine-taking reads validate the engine only after their own arguments.
  assert.throws(() => native.playerProfilesOpen(UNKNOWN_HANDLE, [SYNTHETIC_ACCOUNT]), invalid);
  assert.throws(() => native.playerPlaytimeRead(UNKNOWN_HANDLE, 431960n), invalid);
});

test("an undefined or scalar player ordinal is refused before the handle is consulted", () => {
  const native = nativeAddon();
  const invalid = { code: "INVALID_ARGUMENT", status: STATUS.INVALID_ARGUMENT };
  // The text copy validates its ordinal before the handle, so the scalar identity ordinal and an
  // undefined number are named as argument errors even though the handle is also unknown. The identity
  // is read through `field`, never copied as text.
  assert.throws(
    () => native.playerProfileTextCopy(UNKNOWN_HANDLE, 0, PLAYER_PROFILE_FIELDS.ACCOUNT_ID),
    invalid,
  );
  assert.throws(() => native.playerProfileTextCopy(UNKNOWN_HANDLE, 0, 99), invalid);
  // The field read validates the ordinal before the handle too.
  assert.throws(() => native.playerProfileField(UNKNOWN_HANDLE, 0, 99), invalid);
});

test("the native player marshalling reaches the ABI's own validation", () => {
  const native = nativeAddon();
  const engine = bareEngine(native);
  try {
    const invalid = { code: "INVALID_ARGUMENT", status: STATUS.INVALID_ARGUMENT };
    const unsupported = { code: "UNSUPPORTED", status: STATUS.UNSUPPORTED };

    // The account set is validated before the plane is consulted, so a zero count and a zero identity
    // are caller errors rather than an empty profile set.
    assert.throws(() => native.playerProfilesOpen(engine, []), invalid);
    assert.throws(() => native.playerProfilesOpen(engine, [0n]), invalid);
    // A well-formed set reaches the missing plane.
    assert.throws(() => native.playerProfilesOpen(engine, [SYNTHETIC_ACCOUNT]), unsupported);

    // Playtime validates the App before the plane, then refuses without one.
    assert.throws(() => native.playerPlaytimeRead(engine, 0n), invalid);
    assert.throws(() => native.playerPlaytimeRead(engine, 1n << 40n), invalid);
    assert.throws(() => native.playerPlaytimeRead(engine, 431960n), unsupported);
  } finally {
    assert.equal(native.engineRelease(engine), undefined);
  }
});

test("the native player marshaller rejects wrong types and short arguments", () => {
  const native = nativeAddon();
  const engine = bareEngine(native);
  try {
    // The account list must be a JS array of lossless unsigned bigints at the native boundary; the JS
    // surface is what converts a safe integer, so a bare number here is a type error.
    assert.throws(() => native.playerProfilesOpen(engine, "not an array"), TypeError);
    assert.throws(() => native.playerProfilesOpen(engine, [1]), TypeError);
    assert.throws(() => native.playerPlaytimeRead(engine, 431960), TypeError);

    // Short argument lists never reach the C ABI.
    assert.throws(() => native.playerProfilesOpen(engine), TypeError);
    assert.throws(() => native.playerProfilesCount(), TypeError);
    assert.throws(() => native.playerProfileField(engine, 0), TypeError);
    assert.throws(() => native.playerProfileTextCopy(engine, 0), TypeError);
    assert.throws(() => native.playerPlaytimeRead(engine), TypeError);
  } finally {
    assert.equal(native.engineRelease(engine), undefined);
  }
});
