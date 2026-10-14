'use strict';

const assert = require('node:assert/strict');
const path = require('node:path');
const { test } = require('node:test');
const {
  buildLicenseReport,
  buildSbom,
  inspect,
  parseLockSources,
} = require('./inventory.js');

const ROOT = path.resolve('/workspace/sdk');
const POLICY = {
  allowedRegistrySources: ['registry+https://github.com/rust-lang/crates.io-index'],
  allowedLockSources: ['registry+https://github.com/rust-lang/crates.io-index'],
  allowedDuplicateVersions: {},
  workspaceLicenseIntent: 'Apache-2.0',
  workspaceLicenseIntentReference: 'LICENSE-INTENT.md',
  requireWorkspacePublishFalse: true,
};

function cargoPackage(overrides) {
  return {
    name: 'example',
    version: '1.0.0',
    id: 'registry+https://github.com/rust-lang/crates.io-index#example@1.0.0',
    source: 'registry+https://github.com/rust-lang/crates.io-index',
    license: 'MIT',
    license_file: null,
    manifest_path: '/cargo/registry/src/index/example-1.0.0/Cargo.toml',
    publish: null,
    ...overrides,
  };
}

test('creates deterministic inventory and applies workspace license intent', () => {
  const local = cargoPackage({
    name: 'sc-local',
    id: 'path+file:///workspace/sdk/crates/sc-local#0.1.0',
    version: '0.1.0',
    source: null,
    license: null,
    manifest_path: '/workspace/sdk/crates/sc-local/Cargo.toml',
    publish: [],
  });
  const external = cargoPackage({});
  const result = inspect(
    { packages: [local, external], workspace_members: [local.id] },
    'source = "registry+https://github.com/rust-lang/crates.io-index"\n',
    POLICY,
    ROOT,
  );

  assert.deepEqual(result.findings, []);
  assert.deepEqual(result.packages.map((item) => item.name), ['example', 'sc-local']);
  assert.equal(result.packages[1].license, 'Apache-2.0');
  assert.equal(result.packages[1].licenseBasis, 'workspace-intent');
  assert.equal(result.packages[1].manifestPath, 'crates/sc-local/Cargo.toml');
  assert.match(
    JSON.stringify(buildSbom(result, POLICY)),
    /"inventory:vulnerability-audit","value":"not-performed"/u,
  );
  assert.match(buildLicenseReport(result, POLICY), /not a vulnerability audit or legal approval/u);
});

test('flags missing licenses, unsafe package sources, and lock sources', () => {
  const packages = [
    cargoPackage({ name: 'unlicensed', license: null }),
    cargoPackage({ name: 'git-package', source: 'git+https://example.invalid/repo#1234' }),
    cargoPackage({
      name: 'outside-path',
      id: 'path+file:///outside/outside-path#1.0.0',
      source: null,
      manifest_path: '/outside/outside-path/Cargo.toml',
    }),
  ];
  const result = inspect(
    { packages, workspace_members: [] },
    [
      'source = "registry+https://github.com/rust-lang/crates.io-index"',
      'source = "git+https://example.invalid/repo#1234"',
    ].join('\n'),
    POLICY,
    ROOT,
  );

  assert.ok(result.findings.some((finding) => finding.startsWith('missing license for unlicensed')));
  assert.ok(result.findings.some((finding) => finding.startsWith('git source is not allowed')));
  assert.ok(result.findings.some((finding) => finding.startsWith('path package is outside workspace')));
  assert.ok(result.findings.some((finding) => finding.startsWith('Cargo.lock contains disallowed git source')));
});

test('requires workspace packages to remain unpublished before release approval', () => {
  const publishable = cargoPackage({
    name: 'sc-publishable',
    id: 'path+file:///workspace/sdk/crates/sc-publishable#0.1.0',
    version: '0.1.0',
    source: null,
    manifest_path: '/workspace/sdk/crates/sc-publishable/Cargo.toml',
    publish: null,
  });
  const result = inspect(
    { packages: [publishable], workspace_members: [publishable.id] },
    '',
    POLICY,
    ROOT,
  );

  assert.deepEqual(result.findings, [
    'workspace package is publishable before release approval: sc-publishable 0.1.0',
  ]);
});

test('accepts and normalizes a Cargo license-file declaration', () => {
  const packageWithLicenseFile = cargoPackage({
    license: null,
    license_file: '/cargo/registry/src/index/example-1.0.0/LICENSE',
  });
  const result = inspect(
    { packages: [packageWithLicenseFile], workspace_members: [] },
    '',
    POLICY,
    ROOT,
  );

  assert.deepEqual(result.findings, []);
  assert.equal(result.packages[0].license, 'License file: <cargo-registry>/example-1.0.0/LICENSE');
  assert.deepEqual(buildSbom(result, POLICY).components[0].licenses, [
    { license: { name: 'License file: <cargo-registry>/example-1.0.0/LICENSE' } },
  ]);
});

test('requires exact allowlisting for multiple versions', () => {
  const packages = [
    cargoPackage({ version: '1.0.0', id: 'example@1.0.0' }),
    cargoPackage({ version: '2.0.0', id: 'example@2.0.0' }),
  ];
  const metadata = { packages, workspace_members: [] };
  const denied = inspect(metadata, '', POLICY, ROOT);
  const allowed = inspect(
    metadata,
    '',
    { ...POLICY, allowedDuplicateVersions: { example: ['2.0.0', '1.0.0'] } },
    ROOT,
  );

  assert.deepEqual(denied.findings, ['unexpected duplicate versions for example: 1.0.0, 2.0.0']);
  assert.deepEqual(allowed.findings, []);
});

test('parses and sorts unique Cargo.lock source declarations', () => {
  assert.deepEqual(
    parseLockSources([
      'source = "registry+https://z.invalid/index"',
      'source = "registry+https://a.invalid/index"',
      'source = "registry+https://z.invalid/index"',
    ].join('\n')),
    ['registry+https://a.invalid/index', 'registry+https://z.invalid/index'],
  );
});
