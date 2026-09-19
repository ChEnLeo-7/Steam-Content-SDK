"use strict";

const http = require("node:http");
const path = require("node:path");
const { SteamContentEngine } = require(path.resolve(__dirname, "../../../bindings/node"));

const CONTENT_LENGTH = 8192;
const MAX_RANGE_BYTES = 1024;

function fixtureData() {
  const data = Buffer.allocUnsafe(CONTENT_LENGTH);
  for (let index = 0; index < data.length; index += 1) data[index] = (index * 37 + 11) & 0xff;
  return data;
}

function unsatisfied(res) {
  res.writeHead(416, {
    "Accept-Ranges": "bytes",
    "Content-Range": `bytes */${CONTENT_LENGTH}`,
    "Content-Length": "0",
  });
  res.end();
}

function parseRange(value) {
  if (value === undefined) return null;
  if (!/^bytes=[^,]+$/.test(value)) return { invalid: true };
  const expression = value.slice(6);
  const match = /^(\d*)-(\d*)$/.exec(expression);
  if (!match || (match[1] === "" && match[2] === "")) return { invalid: true };

  let start;
  let end;
  if (match[1] === "") {
    const suffixLength = Number(match[2]);
    if (!Number.isSafeInteger(suffixLength) || suffixLength <= 0) return { invalid: true };
    start = Math.max(CONTENT_LENGTH - suffixLength, 0);
    end = CONTENT_LENGTH - 1;
  } else {
    start = Number(match[1]);
    end = match[2] === "" ? Math.min(CONTENT_LENGTH - 1, start + MAX_RANGE_BYTES - 1) : Number(match[2]);
    if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || start > end || start >= CONTENT_LENGTH) {
      return { invalid: true };
    }
    end = Math.min(end, CONTENT_LENGTH - 1);
  }
  if (end - start + 1 > MAX_RANGE_BYTES) return { invalid: true };
  return { start, end };
}

async function writeStream(req, res, stream, start, length) {
  let position = start;
  let remaining = length;
  let stopped = false;
  const stop = () => {
    if (!stopped) {
      stopped = true;
      stream.cancel();
    }
  };
  req.on("aborted", stop);
  res.on("close", stop);
  try {
    while (!stopped && remaining > 0) {
      const chunkLength = Math.min(256, remaining);
      const chunk = Buffer.alloc(chunkLength);
      const written = stream.readAt(BigInt(position), chunk, 0, chunk.length);
      if (written === 0) break;
      res.write(chunk.subarray(0, written));
      position += written;
      remaining -= written;
    }
    if (!stopped) res.end();
  } finally {
    stream.close();
  }
}

async function createRangeServer() {
  const data = fixtureData();
  const engine = await SteamContentEngine.create();
  const server = http.createServer(async (req, res) => {
    if (req.url !== "/fixture" || (req.method !== "GET" && req.method !== "HEAD")) {
      res.writeHead(404, { "Content-Length": "0" });
      res.end();
      return;
    }
    const range = parseRange(req.headers.range);
    if (range?.invalid) {
      unsatisfied(res);
      return;
    }
    const start = range?.start ?? 0;
    const end = range?.end ?? CONTENT_LENGTH - 1;
    const length = end - start + 1;
    const headers = {
      "Accept-Ranges": "bytes",
      "Content-Length": String(length),
      "Content-Type": "application/octet-stream",
    };
    if (range) headers["Content-Range"] = `bytes ${start}-${end}/${CONTENT_LENGTH}`;
    res.writeHead(range ? 206 : 200, headers);
    if (req.method === "HEAD") {
      res.end();
      return;
    }
    const stream = engine.createPreviewStream(data);
    await writeStream(req, res, stream, start, length);
  });
  const close = () => new Promise((resolve) => {
    engine.close();
    server.close(resolve);
  });
  return { server, close };
}

if (require.main === module) {
  createRangeServer().then(({ server, close }) => {
    const shutdown = async () => {
      await close();
      process.exit(0);
    };
    process.once("SIGTERM", shutdown);
    process.once("SIGINT", shutdown);
    server.listen(0, "127.0.0.1", () => {
      process.stdout.write(`PORT=${server.address().port}\n`);
    });
  }).catch((error) => {
    process.stderr.write(`${error.stack || error}\n`);
    process.exitCode = 1;
  });
}

module.exports = { CONTENT_LENGTH, MAX_RANGE_BYTES, createRangeServer, fixtureData };
