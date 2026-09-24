"use strict";

const assert = require("node:assert/strict");
const path = require("node:path");
const test = require("node:test");

const bindingPath = path.resolve(__dirname, "../../../bindings/node");
const { SESSION_MODE, STATUS, SteamContentEngine } = require(bindingPath);

// Synthetic, non-secret placeholders. No fixture in this file is a real credential or trust bundle;
// a template-shaped PEM string is enough to exercise Buffer marshalling because the library only
// validates a bundle when a session mode uses it.
const SYNTHETIC_TRUST_ROOTS = Buffer.from(
  "-----BEGIN CERTIFICATE-----\nsynthetic marshalling fixture\n-----END CERTIFICATE-----\n",
);
const SYNTHETIC_PROXY_AUTHORIZATION = "synthetic-cm-proxy-authorization";

function nativeAddon() {
  // The test runner always points the environment at the freshly built addon; requiring the same
  // resolved path reuses the module `loadNative` loaded, so no second module instance is created.
  return require(process.env.SC_CONTENT_NODE_ADDON);
}

test("engine settings marshal every ABI field without a network", async () => {
  const engine = await SteamContentEngine.createWithSettings({
    eventCapacity: 8,
    sessionMode: SESSION_MODE.NONE,
    trustRootsPem: SYNTHETIC_TRUST_ROOTS,
    protocolVersion: 0,
    connectAttempts: 0,
    connectTimeoutMs: 0,
    readTimeoutMs: 0,
    writeTimeoutMs: 0,
    handshakeTimeoutMs: 0,
    cmCandidates: "127.0.0.1:27017\n# a comment line is skipped\n127.0.0.1:27018",
    cdnProxy: "127.0.0.1:8081",
    cmProxy: "127.0.0.1:8080",
    cmProxyAuthorization: SYNTHETIC_PROXY_AUTHORIZATION,
  });
  assert.equal(engine.state, "created");
  engine.close();
});

test("trust roots accept a Uint8Array as well as a Buffer", async () => {
  const roots = new Uint8Array(SYNTHETIC_TRUST_ROOTS);
  const engine = await SteamContentEngine.createWithSettings({ eventCapacity: 4, trustRootsPem: roots });
  assert.equal(engine.state, "created");
  engine.close();
});

test("an omitted event capacity takes the published default", async () => {
  const engine = await SteamContentEngine.createWithSettings({ sessionMode: SESSION_MODE.NONE });
  assert.equal(engine.state, "created");
  engine.close();
});

test("settings reject a wrong field type", async () => {
  await assert.rejects(SteamContentEngine.createWithSettings("not an object"), TypeError);
  await assert.rejects(
    SteamContentEngine.createWithSettings({ eventCapacity: 8, trustRootsPem: 42 }),
    TypeError,
  );
  await assert.rejects(
    SteamContentEngine.createWithSettings({ eventCapacity: 8, cmCandidates: 42 }),
    TypeError,
  );
  await assert.rejects(
    SteamContentEngine.createWithSettings({ eventCapacity: 8, sessionMode: "anonymous" }),
    TypeError,
  );
});

test("settings reject a non-positive or non-integer event capacity before the native call", async () => {
  await assert.rejects(SteamContentEngine.createWithSettings({ eventCapacity: 0 }), RangeError);
  await assert.rejects(SteamContentEngine.createWithSettings({ eventCapacity: -1 }), RangeError);
  await assert.rejects(SteamContentEngine.createWithSettings({ eventCapacity: 1.5 }), RangeError);
});

test("the native entry point refuses a missing or non-positive event capacity", () => {
  const native = nativeAddon();
  for (const settings of [{}, { eventCapacity: 0 }, { eventCapacity: -1 }, { eventCapacity: 1.5 }]) {
    assert.throws(() => native.engineCreateWithSettings(settings), {
      code: "INVALID_ARGUMENT",
      status: STATUS.INVALID_ARGUMENT,
    });
  }
  assert.throws(() => native.engineCreateWithSettings("not an object"), TypeError);
  assert.throws(() => native.engineCreateWithSettings({ eventCapacity: "8" }), TypeError);
});

test("a malformed CM candidate or CDN proxy is a typed argument failure", async () => {
  await assert.rejects(
    SteamContentEngine.createWithSettings({ eventCapacity: 8, cmCandidates: "not-a-candidate" }),
    { code: "INVALID_ARGUMENT", status: STATUS.INVALID_ARGUMENT },
  );
  await assert.rejects(
    SteamContentEngine.createWithSettings({ eventCapacity: 8, cdnProxy: "not-a-proxy" }),
    { code: "INVALID_ARGUMENT", status: STATUS.INVALID_ARGUMENT },
  );
});

test("a CM proxy authorization without an endpoint is rejected without echoing it", async () => {
  await assert.rejects(
    SteamContentEngine.createWithSettings({
      eventCapacity: 8,
      cmProxyAuthorization: SYNTHETIC_PROXY_AUTHORIZATION,
    }),
    (error) => {
      assert.equal(error.code, "INVALID_ARGUMENT");
      assert.equal(error.status, STATUS.INVALID_ARGUMENT);
      assert.equal(error.message.includes(SYNTHETIC_PROXY_AUTHORIZATION), false);
      return true;
    },
  );
});

test("a storage root without a session is unsupported, not a silent data plane", async () => {
  await assert.rejects(
    SteamContentEngine.createWithSettings({
      eventCapacity: 8,
      storageRoot: "/tmp/sc-node-settings-marshalling-not-created",
    }),
    { code: "UNSUPPORTED", status: STATUS.UNSUPPORTED },
  );
});

test("a settings-less engine reports the session family as unsupported", async () => {
  const engine = await SteamContentEngine.create({ eventCapacity: 8 });
  assert.throws(() => engine.openSession(), {
    code: "UNSUPPORTED",
    status: STATUS.UNSUPPORTED,
  });
  engine.close();
});

test("session calls map an unknown handle to INVALID_HANDLE", () => {
  const native = nativeAddon();
  const unknown = 0xfffffffffffffff0n;
  assert.throws(() => native.sessionState(unknown), {
    code: "INVALID_HANDLE",
    status: STATUS.INVALID_HANDLE,
  });
  assert.throws(() => native.sessionAccountId(unknown), { code: "INVALID_HANDLE" });
  assert.throws(() => native.sessionCapabilities(unknown), { code: "INVALID_HANDLE" });
  assert.throws(() => native.sessionPollEvent(unknown, 0), { code: "INVALID_HANDLE" });
  assert.throws(() => native.sessionChallenge(unknown), { code: "INVALID_HANDLE" });
  assert.throws(() => native.sessionChallengeText(unknown, 0), { code: "INVALID_HANDLE" });
  assert.throws(() => native.sessionLastError(unknown), { code: "INVALID_HANDLE" });
  assert.throws(() => native.sessionRelease(unknown), { code: "INVALID_HANDLE" });
});
