const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');

const root = path.resolve(__dirname, '..', '..');
const source = fs.readFileSync(
  path.join(root, 'bindings/android/src/main/c/sc_content_jni.c'),
  'utf8',
);

function functionBody(name) {
  const marker = source.indexOf(`${name}(`);
  assert.notEqual(marker, -1, `missing ${name}`);
  const open = source.indexOf('{', marker);
  assert.notEqual(open, -1, `missing body for ${name}`);
  let depth = 0;
  for (let index = open; index < source.length; index += 1) {
    if (source[index] === '{') depth += 1;
    if (source[index] === '}') {
      depth -= 1;
      if (depth === 0) return source.slice(open + 1, index);
    }
  }
  assert.fail(`unterminated body for ${name}`);
}

const secretInputs = [
  'Java_io_steamcontent_sdk_NativeBindings_sessionBeginAccountLogon',
  'Java_io_steamcontent_sdk_NativeBindings_sessionRespondToChallenge',
  'Java_io_steamcontent_sdk_NativeBindings_sessionRestore',
  'Java_io_steamcontent_sdk_NativeBindings_engineCreateWithSettings',
];

test('the explicit wipe is bounded and compiler-resistant', () => {
  const body = functionBody('secure_wipe');
  assert.match(body, /volatile uint8_t\s*\*/);
  assert.match(body, /while \(length > 0\)/);
  assert.match(body, /length--/);
  assert.doesNotMatch(body, /memset/);
});

test('credential inputs use owned native copies and wipe every acquired copy', () => {
  for (const name of secretInputs) {
    const body = functionBody(name);
    assert.match(body, /copy_secret_bytes/);
    assert.match(body, /secure_free/);
    assert.doesNotMatch(body, /GetByteArrayElements/);
    assert.doesNotMatch(body, /ReleaseByteArrayElements/);
  }
});

test('chunk key uses an owned wiped copy without modifying its Java array', () => {
  const body = functionBody('Java_io_steamcontent_sdk_NativeBindings_chunkDecode');
  assert.match(body, /copy_secret_bytes\(env, key,/);
  assert.match(body, /secure_free\(key_bytes, key_copy_length\)/);
  assert.doesNotMatch(body, /GetByteArrayElements\(env, key,/);
  assert.doesNotMatch(body, /ReleaseByteArrayElements\(env, key,/);
});

test('refresh-token output is staged natively, copied once, then wiped', () => {
  const body = functionBody('Java_io_steamcontent_sdk_NativeBindings_sessionRefreshToken');
  assert.match(body, /uint8_t\* bytes = malloc\(capacity\)/);
  assert.match(body, /SetByteArrayRegion\(env, result/);
  assert.match(body, /secure_free\(bytes, capacity\)/);
  assert.doesNotMatch(body, /GetByteArrayElements/);
  assert.doesNotMatch(body, /ReleaseByteArrayElements/);
});

test('secret helper never writes back into the caller Java array', () => {
  const body = functionBody('copy_secret_bytes');
  assert.match(body, /GetByteArrayRegion/);
  assert.doesNotMatch(body, /SetByteArrayRegion/);
  assert.doesNotMatch(body, /GetByteArrayElements/);
});
