"use strict";

const assert = require("node:assert/strict");
const http = require("node:http");
const test = require("node:test");
const { CONTENT_LENGTH, MAX_RANGE_BYTES, createRangeServer, fixtureData } = require("./server");

let server;
let closeServer;
let port;
const expected = fixtureData();

test.before(async () => {
  ({ server, close: closeServer } = await createRangeServer());
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  port = server.address().port;
});

test.after(async () => {
  await closeServer();
});

function request(headers = {}, method = "GET") {
  return new Promise((resolve, reject) => {
    const req = http.request({ hostname: "127.0.0.1", port, path: "/fixture", method, headers }, (res) => {
      const chunks = [];
      res.on("data", (chunk) => chunks.push(chunk));
      res.on("end", () => resolve({ statusCode: res.statusCode, headers: res.headers, body: Buffer.concat(chunks) }));
    });
    req.on("error", reject);
    req.end();
  });
}

test("serves the full fixture and HEAD without reading a body", async () => {
  const full = await request();
  assert.equal(full.statusCode, 200);
  assert.equal(full.headers["accept-ranges"], "bytes");
  assert.equal(full.headers["content-length"], String(CONTENT_LENGTH));
  assert.deepEqual(full.body, expected);

  const head = await request({}, "HEAD");
  assert.equal(head.statusCode, 200);
  assert.equal(head.headers["content-length"], String(CONTENT_LENGTH));
  assert.equal(head.body.length, 0);
});

test("seeks with ordinary, open-ended, and suffix single ranges", async () => {
  for (const [header, start, end] of [["bytes=100-199", 100, 199], ["bytes=200-", 200, 200 + MAX_RANGE_BYTES - 1], ["bytes=-64", CONTENT_LENGTH - 64, CONTENT_LENGTH - 1]]) {
    const response = await request({ Range: header });
    assert.equal(response.statusCode, 206);
    assert.equal(response.headers["content-range"], `bytes ${start}-${end}/${CONTENT_LENGTH}`);
    assert.equal(response.headers["content-length"], String(end - start + 1));
    assert.deepEqual(response.body, expected.subarray(start, end + 1));
  }
});

test("rejects malformed, unsatisfiable, oversized, and multipart ranges", async () => {
  for (const header of ["bytes=wat", "bytes=8192-8192", "bytes=9000-9001", "bytes=0-1024", "bytes=0-1,4-5"]) {
    const response = await request({ Range: header });
    assert.equal(response.statusCode, 416);
    assert.equal(response.headers["content-range"], `bytes */${CONTENT_LENGTH}`);
    assert.equal(response.body.length, 0);
  }
});

test("a disconnected client cancels and closes its request stream", async () => {
  await new Promise((resolve, reject) => {
    const req = http.request({ hostname: "127.0.0.1", port, path: "/fixture", headers: { Range: "bytes=0-1023" } });
    req.on("response", (res) => {
      res.once("data", () => {
        req.destroy();
        setImmediate(resolve);
      });
    });
    req.on("error", (error) => {
      if (error.code !== "ECONNRESET") reject(error);
    });
    req.end();
  });
});
