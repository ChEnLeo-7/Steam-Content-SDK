'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const checker = path.resolve(__dirname, '../../scripts/check-android-elf-16k.js');
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'sc-elf-16k-test-'));

function elf(align, offset, vaddr, type = 1) {
  const b = Buffer.alloc(120);
  b.writeUInt32LE(0x464c457f, 0);
  b[4] = 2;
  b[5] = 1;
  b[6] = 1;
  b.writeUInt16LE(3, 16);
  b.writeUInt16LE(183, 18);
  b.writeUInt32LE(1, 20);
  b.writeBigUInt64LE(64n, 32);
  b.writeUInt16LE(64, 52);
  b.writeUInt16LE(56, 54);
  b.writeUInt16LE(1, 56);
  b.writeUInt32LE(type, 64);
  b.writeBigUInt64LE(offset, 72);
  b.writeBigUInt64LE(vaddr, 80);
  b.writeBigUInt64LE(align, 112);
  return b;
}

function run(name, bytes) {
  const file = path.join(dir, name);
  fs.writeFileSync(file, bytes, { flag: 'wx' });
  return spawnSync(process.execPath, [checker, file], { encoding: 'utf8' });
}

test('accepts a 16 KiB aligned and congruent load segment', () => {
  assert.equal(run('valid.so', elf(16384n, 0x23n, 0x4023n)).status, 0);
});

test('rejects 4 KiB alignment', () => {
  assert.equal(run('small-align.so', elf(4096n, 0n, 0n)).status, 1);
});

test('rejects an alignment that is not a power of two', () => {
  assert.equal(run('non-power-of-two-align.so', elf(24576n, 0n, 0n)).status, 1);
});

test('rejects a 64 KiB segment whose offset is only 16 KiB congruent', () => {
  assert.equal(run('wrong-64k-congruence.so', elf(65536n, 0x4000n, 0n)).status, 1);
});

test('rejects incongruent offset and virtual address', () => {
  assert.equal(run('incongruent.so', elf(16384n, 1n, 0n)).status, 1);
});

test('rejects an ELF without load segments', () => {
  assert.equal(run('no-load.so', elf(16384n, 0n, 0n, 2)).status, 1);
});

test('rejects a truncated program header table', () => {
  assert.equal(run('truncated.so', elf(16384n, 0n, 0n).subarray(0, 80)).status, 1);
});

test('rejects an invalid ELF version or non-shared object', () => {
  const version = elf(16384n, 0n, 0n);
  version[6] = 0;
  assert.equal(run('version.so', version).status, 1);
  const type = elf(16384n, 0n, 0n);
  type.writeUInt16LE(2, 16);
  assert.equal(run('type.so', type).status, 1);
});

test('rejects an out-of-range or oversized load segment', () => {
  const outOfRange = elf(16384n, 0n, 0n);
  outOfRange.writeBigUInt64LE(121n, 96);
  outOfRange.writeBigUInt64LE(121n, 104);
  assert.equal(run('out-of-range.so', outOfRange).status, 1);
  const oversized = elf(16384n, 0n, 0n);
  oversized.writeBigUInt64LE(2n, 96);
  oversized.writeBigUInt64LE(1n, 104);
  assert.equal(run('oversized.so', oversized).status, 1);
});

test('rejects invalid ELF header size and overlapping program headers', () => {
  const header = elf(16384n, 0n, 0n);
  header.writeUInt16LE(0, 52);
  assert.equal(run('header-size.so', header).status, 1);
  const overlap = elf(16384n, 0n, 0n);
  overlap.writeBigUInt64LE(32n, 32);
  assert.equal(run('overlap.so', overlap).status, 1);
});

test('rejects overflowing virtual address range', () => {
  const b = elf(16384n, 0n, 0xffffffffffffc000n);
  b.writeBigUInt64LE(16384n, 104);
  assert.equal(run('virtual-overflow.so', b).status, 1);
});

test('rejects a bad second load segment', () => {
  const b = Buffer.alloc(176);
  elf(16384n, 0n, 0n).copy(b);
  b.writeUInt16LE(2, 56);
  b.writeUInt32LE(1, 120);
  b.writeBigUInt64LE(1n, 128);
  b.writeBigUInt64LE(16384n, 168);
  assert.equal(run('second-load.so', b).status, 1);
});
