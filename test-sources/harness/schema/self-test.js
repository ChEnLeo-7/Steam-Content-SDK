'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { test } = require('node:test');
const { sha256, validateLock, verifyDirectory } = require('../../../tools/schema/provenance.js');
const { collectMessageDefinitions, parseMessage, rustIdentifier } = require('../../../tools/schema/generate.js');

const LICENSE_TEXT = 'This is free and unencumbered software released into the public domain.\n';
const README_TEXT = 'candidate provenance\n';

function fixtureLock() {
  const commit = 'a'.repeat(40);
  return {
    formatVersion: 1,
    source: {
      canonicalRepositoryUrl: 'https://github.com/SteamTracking/Protobufs',
      historicalRedirectUrl: 'https://github.com/SteamDatabase/Protobufs',
      commit,
      retrievalDate: '2026-09-14',
      extractionMechanismNote: 'Synthetic self-test fixture.',
    },
    license: {
      declared: 'Unlicense',
      path: 'LICENSE',
      url: `https://raw.githubusercontent.com/SteamTracking/Protobufs/${commit}/LICENSE`,
      sha256: sha256(LICENSE_TEXT),
    },
    policyStatus: 'owner-approved-development-public-source',
    legalStatus: 'blocked',
    allowedSchemaPaths: [],
    files: [
      { path: 'LICENSE', role: 'provenance', sha256: sha256(LICENSE_TEXT) },
      { path: 'README.md', role: 'provenance', sha256: sha256(README_TEXT) },
    ],
  };
}

function schemaFixtureLock() {
  const lock = fixtureLock();
  lock.allowedSchemaPaths = ['steam/base.proto', 'steam/login.proto'];
  lock.files.push(
    {
      path: 'steam/base.proto',
      role: 'schema',
      sha256: sha256('syntax = "proto2";\n'),
      imports: [],
    },
    {
      path: 'steam/login.proto',
      role: 'schema',
      sha256: sha256('import "base.proto";\n'),
      imports: ['base.proto'],
    },
  );
  return lock;
}

function withFixture(callback) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'sc-schema-test-'));
  fs.writeFileSync(path.join(directory, 'LICENSE'), LICENSE_TEXT);
  fs.writeFileSync(path.join(directory, 'README.md'), README_TEXT);
  try {
    callback(directory);
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
}

function withSchemaFixture(callback) {
  withFixture((directory) => {
    fs.mkdirSync(path.join(directory, 'steam'));
    fs.writeFileSync(path.join(directory, 'steam/base.proto'), 'syntax = "proto2";\n');
    fs.writeFileSync(path.join(directory, 'steam/login.proto'), 'import "base.proto";\n');
    callback(directory);
  });
}

test('accepts exact pins and verifies a complete declared input set', () => {
  withFixture((directory) => assert.doesNotThrow(() => verifyDirectory(fixtureLock(), directory)));
});

test('detects content hash drift', () => {
  withFixture((directory) => {
    fs.writeFileSync(path.join(directory, 'README.md'), 'drift\n');
    assert.throws(() => verifyDirectory(fixtureLock(), directory), /SHA-256 mismatch for README\.md/u);
  });
});

test('rejects unpinned refs', () => {
  const lock = fixtureLock();
  lock.source.commit = 'main';
  assert.throws(() => validateLock(lock), /exact lowercase 40-hex/u);
});

test('rejects traversal and absolute paths', () => {
  for (const unsafePath of ['../outside.proto', 'nested/../../outside.proto', '/absolute.proto', 'nested\\outside.proto']) {
    const lock = fixtureLock();
    lock.allowedSchemaPaths = [unsafePath];
    assert.throws(() => validateLock(lock), /unsafe path/u);
  }
});

test('detects undeclared downloaded files', () => {
  withFixture((directory) => {
    fs.writeFileSync(path.join(directory, 'unexpected.proto'), 'syntax = "proto2";\n');
    assert.throws(() => verifyDirectory(fixtureLock(), directory), /undeclared files: unexpected\.proto/u);
  });
});

test('detects license metadata and content mismatch', () => {
  const metadataMismatch = fixtureLock();
  metadataMismatch.license.sha256 = 'b'.repeat(64);
  assert.throws(() => validateLock(metadataMismatch), /license metadata does not match/u);

  withFixture((directory) => {
    const lock = fixtureLock();
    const replacement = 'Not the declared license.\n';
    fs.writeFileSync(path.join(directory, 'LICENSE'), replacement);
    lock.license.sha256 = sha256(replacement);
    lock.files[0].sha256 = sha256(replacement);
    assert.throws(() => verifyDirectory(lock, directory), /license content does not match/u);
  });
});

test('requires schema files to be both individually declared and allowlisted', () => {
  const undeclared = fixtureLock();
  undeclared.allowedSchemaPaths = ['steam/example.proto'];
  assert.throws(() => validateLock(undeclared), /approved schema is undeclared/u);

  const unapproved = fixtureLock();
  unapproved.files.push({ path: 'steam/example.proto', role: 'schema', sha256: 'c'.repeat(64) });
  assert.throws(() => validateLock(unapproved), /schema declaration\/allowlist mismatch/u);

  const disguised = fixtureLock();
  disguised.files.push({ path: 'steam/example.proto', role: 'provenance', sha256: 'c'.repeat(64) });
  assert.throws(() => validateLock(disguised), /unapproved provenance path|must use the schema role/u);
});

test('accepts and verifies a complete schema import closure', () => {
  withSchemaFixture((directory) => assert.doesNotThrow(() => verifyDirectory(schemaFixtureLock(), directory)));
});

test('rejects a schema import outside the approved closure', () => {
  const lock = schemaFixtureLock();
  lock.files[3].imports = ['missing.proto'];
  assert.throws(() => validateLock(lock), /outside the approved closure/u);
});

test('detects schema import drift', () => {
  withSchemaFixture((directory) => {
    const drifted = 'import "other.proto";\n';
    fs.writeFileSync(path.join(directory, 'steam/login.proto'), drifted);
    const lock = schemaFixtureLock();
    lock.files[3].sha256 = sha256(drifted);
    assert.throws(() => verifyDirectory(lock, directory), /schema import closure mismatch/u);
  });
});

test('parses proto2 authentication fields deterministically', () => {
  const source = `
    message CMsgLogin {
      optional uint32 protocol_version = 1;
      optional string account_name = 50 [default = ""];
      repeated bytes tokens = 51;
    }
  `;
  assert.deepEqual(parseMessage(source, 'CMsgLogin'), [
    { label: 'optional', type: 'uint32', name: 'protocol_version', number: 1 },
    { label: 'optional', type: 'string', name: 'account_name', number: 50 },
    { label: 'repeated', type: 'bytes', name: 'tokens', number: 51 },
  ]);
  assert.equal(rustIdentifier('CMsgClientHeartBeat'), 'c_msg_client_heart_beat');
});

test('ignores nested message fields when parsing a parent message', () => {
  const source = `
    message Outer {
      message Nested {
        optional uint32 nested_value = 1;
      }
      optional uint32 outer_value = 1;
      repeated Nested nested = 2;
    }
  `;
  assert.deepEqual(parseMessage(source, 'Outer'), [
    { label: 'optional', type: 'uint32', name: 'outer_value', number: 1 },
    { label: 'repeated', type: 'Nested', name: 'nested', number: 2 },
  ]);
});

test('collects nested message definitions with stable fully qualified names', () => {
  const source = `
    message Outer {
      message Nested {
        message Leaf {
          optional uint32 leaf_value = 1;
        }
        optional uint32 nested_value = 1;
      }
      optional uint32 outer_value = 1;
    }
  `;
  assert.deepEqual(
    collectMessageDefinitions(source, 'Outer').map((definition) => definition.fullName),
    ['Outer', 'Outer.Nested', 'Outer.Nested.Leaf'],
  );
});

test('keeps braces and comment markers inside schema strings', () => {
  const source = `
    message Outer {
       optional string value = 1 [default = "https://example.test/{value}//literal message Fake {}"]; // comment
      message Nested {
        optional uint32 nested_value = 1;
      }
    }
  `;
  assert.deepEqual(parseMessage(source, 'Outer'), [
    {
      label: 'optional',
      type: 'string',
      name: 'value',
      number: 1,
    },
  ]);
});

test('rejects malformed and duplicate generated field definitions', () => {
  assert.throws(() => parseMessage('message Empty {}', 'Empty'), /no parseable fields/u);
  assert.throws(
    () => parseMessage('message Duplicate {\noptional uint32 first = 1;\noptional uint32 second = 1;\n}', 'Duplicate'),
    /invalid or duplicate field number/u,
  );
});
