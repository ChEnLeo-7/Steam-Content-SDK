"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const { SteamContentEngine, WORKSHOP_PERSONAL_SORTS } = require("../../../bindings/node");

test("personal ordering defaults and explicit values reach the native adapter unchanged", () => {
  const calls = [];
  const binding = {
    workshopPersonalItems(engine, request) {
      calls.push({ engine, request });
      return 71n;
    },
  };
  const engine = new SteamContentEngine(binding, 17n);
  engine.workshopPersonalItems({ accountId: 23n, list: 2, pageSize: 8 });
  assert.deepEqual(calls[0], {
    engine: 17n,
    request: { accountId: 23n, list: 2, pageSize: 8, pageOffset: 0, appId: 0, sort: 0 },
  });
  assert.deepEqual(Object.values(WORKSHOP_PERSONAL_SORTS), [0, 1, 2, 3, 4]);
  assert.ok(Object.isFrozen(WORKSHOP_PERSONAL_SORTS));
  for (const sort of Object.values(WORKSHOP_PERSONAL_SORTS)) {
    engine.workshopPersonalItems({ accountId: 23n, list: 3, pageSize: 8, pageOffset: 16, appId: 431960, sort });
    assert.deepEqual(calls.at(-1).request, { accountId: 23n, list: 3, pageSize: 8, pageOffset: 16, appId: 431960, sort });
  }
  const count = calls.length;
  for (const sort of [-1, 5, 1.5, "2"]) {
    assert.throws(() => engine.workshopPersonalItems({ accountId: 23n, list: 2, pageSize: 8, sort }));
  }
  assert.equal(calls.length, count);
});
