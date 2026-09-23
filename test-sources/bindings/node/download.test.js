"use strict";

const assert = require("node:assert/strict");
const path = require("node:path");
const test = require("node:test");

const bindingPath = path.resolve(__dirname, "../../../bindings/node");
const {
  CAPABILITIES,
  STATUS,
  SteamContentEngine,
  TASK_EVENT_KINDS,
  TASK_FAILURES,
  TASK_STATES,
} = require(bindingPath);

const UNKNOWN_HANDLE = 0xfffffffffffffff0n;

function nativeAddon() {
  // The test runner always points the environment at the freshly built addon; requiring the same
  // resolved path reuses the module `loadNative` loaded, so no second module instance is created.
  return require(process.env.SC_CONTENT_NODE_ADDON);
}

/** A settings-less engine has no session and therefore no data plane. */
function bareEngine(native) {
  return native.engineCreate(8);
}

test("a download marshals with and without a destination and stops at the missing data plane", async () => {
  const engine = await SteamContentEngine.create({ eventCapacity: 8 });
  // No storage root and no session, so the C ABI reports UNSUPPORTED instead of handing back a task.
  // Both calls reach that same check, which is the observable part of the marshalling here: without a
  // data plane the destination's own safety check cannot run, so only the request's shape is exercised.
  assert.throws(() => engine.startDownload(7, 8, 9), {
    code: "UNSUPPORTED",
    status: STATUS.UNSUPPORTED,
  });
  assert.throws(() => engine.startDownload(7n, 8n, 9n, "wallpapers/12345"), {
    code: "UNSUPPORTED",
    status: STATUS.UNSUPPORTED,
  });
  // The destination is a host input; the native marshaller reads it as a string or null, and any other
  // type is refused with a TypeError before the C ABI sees a request.
  assert.throws(() => engine.startDownload(7, 8, 9, 42), TypeError);
  assert.throws(() => engine.startDownload(-1, 8), RangeError);
  engine.close();
  assert.throws(() => engine.startDownload(7, 8), { code: "CLOSED", status: STATUS.CLOSED });
});

test("the native download entry point validates like the C ABI and issues no task", () => {
  const native = nativeAddon();
  const engine = bareEngine(native);
  try {
    // The destination is read before the engine lookup, so a well-formed request against a handle the
    // library never issued reports the handle, not the request.
    assert.throws(() => native.downloadStart(UNKNOWN_HANDLE, 7n, 8n, 9n, null), {
      code: "INVALID_HANDLE",
      status: STATUS.INVALID_HANDLE,
    });
    assert.throws(() => native.downloadStart(UNKNOWN_HANDLE, 7n, 8n, 9n, "wallpapers/12345"), {
      code: "INVALID_HANDLE",
    });
    // An empty destination is the empty field, so it travels exactly like an omitted one.
    assert.throws(() => native.downloadStart(UNKNOWN_HANDLE, 7n, 8n, 9n, ""), {
      code: "INVALID_HANDLE",
    });
    // A zero app or depot is the ABI's own rule and comes before any handle lookup.
    assert.throws(() => native.downloadStart(UNKNOWN_HANDLE, 0n, 8n, 9n, null), {
      code: "INVALID_ARGUMENT",
      status: STATUS.INVALID_ARGUMENT,
    });
    assert.throws(() => native.downloadStart(UNKNOWN_HANDLE, 7n, 0n, 9n, null), {
      code: "INVALID_ARGUMENT",
    });
    // A destination that is not a string is a marshalling error, and short arguments never reach the ABI.
    assert.throws(() => native.downloadStart(engine, 7n, 8n, 9n, 42), TypeError);
    assert.throws(() => native.downloadStart(engine, 7n, 8n, 9n), TypeError);
    assert.throws(() => native.downloadStart(engine), TypeError);
    assert.throws(() => native.downloadStart(), TypeError);
  } finally {
    assert.equal(native.engineRelease(engine), undefined);
  }
});

test("a placeholder task reports its own state and refuses download-only controls", () => {
  const native = nativeAddon();
  const engine = bareEngine(native);
  try {
    native.engineStart(engine);
    const task = native.taskCreate(engine);
    // Nothing behind a placeholder task has published an event or a diagnostic.
    assert.deepEqual(native.taskStatus(task), {
      state: 0,
      networkBytes: 0n,
      decodedBytes: 0n,
      writtenBytes: 0n,
      committedBytes: 0n,
      cacheBytes: 0n,
      duplicateBytes: 0n,
      totalDecodedBytes: 0n,
      errorOrdinal: 0n,
    });
    assert.equal(native.taskPollEvent(task, 0), null);
    assert.equal(native.taskLastError(task), null);
    // Pause and resume are download controls; the placeholder has no download work to control.
    assert.throws(() => native.taskPause(task), { code: "UNSUPPORTED", status: STATUS.UNSUPPORTED });
    assert.throws(() => native.taskResume(task), { code: "UNSUPPORTED", status: STATUS.UNSUPPORTED });
    native.taskCancel(task);
    assert.equal(native.taskStatus(task).state, TASK_STATES.indexOf("cancelled"));
    native.taskRelease(task);
    assert.throws(() => native.taskStatus(task), { code: "INVALID_HANDLE" });
  } finally {
    assert.equal(native.engineRelease(engine), undefined);
  }
});

test("task calls map an unknown handle to INVALID_HANDLE", () => {
  const native = nativeAddon();
  assert.throws(() => native.taskStatus(UNKNOWN_HANDLE), {
    code: "INVALID_HANDLE",
    status: STATUS.INVALID_HANDLE,
  });
  assert.throws(() => native.taskPollEvent(UNKNOWN_HANDLE, 0), { code: "INVALID_HANDLE" });
  assert.throws(() => native.taskLastError(UNKNOWN_HANDLE), { code: "INVALID_HANDLE" });
  assert.throws(() => native.taskPause(UNKNOWN_HANDLE), { code: "INVALID_HANDLE" });
  assert.throws(() => native.taskResume(UNKNOWN_HANDLE), { code: "INVALID_HANDLE" });
  assert.throws(() => native.taskCancel(UNKNOWN_HANDLE), { code: "INVALID_HANDLE" });
  assert.throws(() => native.taskRelease(UNKNOWN_HANDLE), { code: "INVALID_HANDLE" });
});

test("a stream request is validated before the capability check", () => {
  const native = nativeAddon();
  const engine = bareEngine(native);
  try {
    // The whole struct is required, and the ABI checks the identity, the path, and the handle in that
    // order, so each failure names the field that was wrong rather than an absent data plane.
    assert.throws(() => native.streamOpen(engine, { appId: 0n, depotId: 8n, filePath: "a" }), {
      code: "INVALID_ARGUMENT",
      status: STATUS.INVALID_ARGUMENT,
    });
    assert.throws(() => native.streamOpen(engine, { appId: 7n, depotId: 0n, filePath: "a" }), {
      code: "INVALID_ARGUMENT",
    });
    assert.throws(() => native.streamOpen(engine, { appId: 7n, depotId: 8n, filePath: "" }), {
      code: "INVALID_ARGUMENT",
    });
    assert.throws(() => native.streamOpen(engine, { appId: 7n, depotId: 8n }), {
      code: "INVALID_ARGUMENT",
    });
    // A well-formed request for an engine nobody registered reports the handle.
    assert.throws(
      () =>
        native.streamOpen(UNKNOWN_HANDLE, {
          appId: 7n,
          depotId: 8n,
          manifestId: 9n,
          filePath: "movies/clip.bin",
          cacheCapacityBytes: 1024n,
          retryLimit: 3,
        }),
      { code: "INVALID_HANDLE", status: STATUS.INVALID_HANDLE },
    );
    // The request object and its fields are typed, and short arguments never reach the ABI.
    assert.throws(() => native.streamOpen(engine, "not a request"), TypeError);
    assert.throws(
      () => native.streamOpen(engine, { appId: 7, depotId: 8, filePath: "a" }),
      TypeError,
    );
    assert.throws(
      () => native.streamOpen(engine, { appId: 7n, depotId: 8n, filePath: "a", retryLimit: -1 }),
      RangeError,
    );
    assert.throws(() => native.streamOpen(engine), TypeError);
  } finally {
    assert.equal(native.engineRelease(engine), undefined);
  }
});

test("an engine without a data plane refuses a range stream", async () => {
  const engine = await SteamContentEngine.create({ eventCapacity: 8 });
  assert.throws(() => engine.openRangeStream(7, 8, "movies/clip.bin"), {
    code: "UNSUPPORTED",
    status: STATUS.UNSUPPORTED,
  });
  engine.close();
  assert.throws(() => engine.openRangeStream(7, 8, "movies/clip.bin"), {
    code: "CLOSED",
    status: STATUS.CLOSED,
  });
});

test("the task and capability ordinals are exported frozen", () => {
  assert.equal(TASK_STATES.length, 10);
  assert.equal(TASK_STATES[0], "queued");
  assert.equal(TASK_STATES[7], "completed");
  assert.equal(TASK_EVENT_KINDS.COMPLETED, 14);
  assert.equal(TASK_EVENT_KINDS.PAUSED, 17);
  assert.equal(TASK_FAILURES.NONE, 0);
  assert.equal(TASK_FAILURES.INVALID_INPUT, 6);
  assert.equal(CAPABILITIES.DOWNLOAD_CONTROL, 16);
  assert.equal(CAPABILITIES.RANGE_STREAM, 32);
  assert.ok(Object.isFrozen(TASK_STATES));
  assert.ok(Object.isFrozen(TASK_EVENT_KINDS));
  assert.ok(Object.isFrozen(TASK_FAILURES));
  assert.ok(Object.isFrozen(CAPABILITIES));
});
