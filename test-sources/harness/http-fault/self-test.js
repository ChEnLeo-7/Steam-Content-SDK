'use strict';

const assert = require('node:assert/strict');
const http = require('node:http');
const { test } = require('node:test');
const { BODIES, createFaultServer } = require('./server.js');

const REQUEST_TIMEOUT_MS = 1_000;

function request(origin, path) {
  return new Promise((resolve, reject) => {
    const startedAt = Date.now();
    const req = http.get(`${origin}${path}`);
    const deadline = setTimeout(() => {
      req.destroy(new Error(`request timed out: ${path}`));
    }, REQUEST_TIMEOUT_MS);

    req.once('error', (error) => {
      clearTimeout(deadline);
      reject(error);
    });
    req.once('response', (response) => {
      const headersAt = Date.now();
      const chunks = [];
      const chunkTimes = [];

      response.on('data', (chunk) => {
        chunks.push(chunk);
        chunkTimes.push(Date.now());
      });
      response.once('end', () => {
        clearTimeout(deadline);
        resolve({
          statusCode: response.statusCode,
          headers: response.headers,
          body: Buffer.concat(chunks).toString('utf8'),
          startedAt,
          headersAt,
          chunkTimes,
        });
      });
      response.once('aborted', () => {
        clearTimeout(deadline);
        reject(new Error(`response aborted: ${path}`));
      });
      response.once('error', (error) => {
        clearTimeout(deadline);
        reject(error);
      });
    });
  });
}

async function assertFramingFailure(origin, path) {
  await assert.rejects(request(origin, path), /aborted|socket hang up|reset|terminated/i);
}

test('HTTP fault harness serves every deterministic case', { timeout: 5_000 }, async (context) => {
  const harness = createFaultServer();
  const origin = await harness.start();
  context.after(() => harness.close());

  const success = await request(origin, '/success');
  assert.equal(success.statusCode, 200);
  assert.equal(success.body, BODIES.success);
  assert.equal(Number(success.headers['content-length']), Buffer.byteLength(BODIES.success));

  for (const [path, location] of [
    ['/redirect-to-success', 'https://redirect.test/success'],
    ['/relative-redirect', '../success'],
    ['/redirect-loop-a', '/redirect-loop-b'],
    ['/redirect-loop-b', '/redirect-loop-a'],
    ['/redirect-http-downgrade', 'http://redirect.test/success'],
    ['/redirect-unbound-host', 'https://unbound.test/success'],
  ]) {
    const redirect = await request(origin, path);
    assert.equal(redirect.statusCode, 302);
    assert.equal(redirect.headers.location, location);
  }

  const delayedHeaders = await request(origin, '/delayed-headers');
  assert.equal(delayedHeaders.body, BODIES.delayedHeaders);
  assert.ok(
    delayedHeaders.headersAt - delayedHeaders.startedAt >= harness.delays.headers - 20,
    'headers arrived before the configured delay',
  );

  const delayedFirstByte = await request(origin, '/delayed-first-byte');
  assert.equal(delayedFirstByte.body, BODIES.delayedFirstByte);
  assert.ok(
    delayedFirstByte.headersAt - delayedFirstByte.startedAt < harness.delays.firstByte,
    'headers were not flushed before the first-byte delay',
  );
  assert.ok(
    delayedFirstByte.chunkTimes[0] - delayedFirstByte.headersAt >= harness.delays.firstByte - 20,
    'first body byte arrived before the configured delay',
  );

  const stalled = await request(origin, '/body-stall');
  assert.equal(stalled.body, BODIES.bodyStallParts.join(''));
  assert.ok(stalled.chunkTimes.length >= 2, 'body stall did not split the response body');
  assert.ok(
    stalled.chunkTimes.at(-1) - stalled.chunkTimes[0] >= harness.delays.bodyStall - 20,
    'body resumed before the configured stall elapsed',
  );

  await assertFramingFailure(origin, '/truncation');
  await assertFramingFailure(origin, '/wrong-content-length');

  const status = await request(origin, '/status?code=418');
  assert.equal(status.statusCode, 418);
  assert.equal(status.body, 'status-418\n');
  const invalidStatus = await request(origin, '/status?code=200');
  assert.equal(invalidStatus.statusCode, 400);

  const chunked = await request(origin, '/chunked');
  assert.equal(chunked.headers['transfer-encoding'], 'chunked');
  assert.equal(chunked.headers['content-length'], undefined);
  assert.equal(chunked.body, BODIES.chunks.join(''));
  assert.equal(chunked.chunkTimes.length, BODIES.chunks.length);
});
