#!/usr/bin/env node
'use strict';

const fs = require('node:fs');

function check(path) {
  const b = fs.readFileSync(path);
  if (b.length < 64 || b.readUInt32LE(0) !== 0x464c457f || b[4] !== 2 || b[5] !== 1 || b[6] !== 1 ||
      b.readUInt16LE(16) !== 3 || b.readUInt16LE(18) !== 183 || b.readUInt32LE(20) !== 1 || b.readUInt16LE(52) !== 64) {
    throw new Error(`${path}: expected current little-endian AArch64 ELF64 shared object`);
  }
  const phoff = b.readBigUInt64LE(32);
  const size = b.readUInt16LE(54);
  const count = b.readUInt16LE(56);
  if (phoff < 64n || size < 56 || count === 0 || phoff + BigInt(size) * BigInt(count) > BigInt(b.length)) {
    throw new Error(`${path}: invalid program header table`);
  }
  let loads = 0;
  let valid = true;
  for (let i = 0; i < count; i++) {
    const p = Number(phoff + BigInt(size) * BigInt(i));
    if (b.readUInt32LE(p) !== 1) continue;
    loads++;
    const offset = b.readBigUInt64LE(p + 8);
    const vaddr = b.readBigUInt64LE(p + 16);
    const filesz = b.readBigUInt64LE(p + 32);
    const memsz = b.readBigUInt64LE(p + 40);
    const align = b.readBigUInt64LE(p + 48);
    const ok = offset + filesz <= BigInt(b.length) && filesz <= memsz && vaddr + memsz <= 0xffffffffffffffffn &&
      align >= 16384n && (align & (align - 1n)) === 0n && offset % 16384n === vaddr % 16384n && offset % align === vaddr % align;
    console.log(`${path}: PT_LOAD ${i} offset=0x${offset.toString(16)} vaddr=0x${vaddr.toString(16)} align=0x${align.toString(16)} ${ok ? 'OK' : 'FAIL'}`);
    valid &&= ok;
  }
  if (!loads || !valid) throw new Error(`${path}: 16 KiB PT_LOAD validation failed`);
}

if (process.argv.length < 3) {
  console.error('usage: node check-android-elf-16k.js <ELF>...');
  process.exit(2);
}
let failed = false;
for (const path of process.argv.slice(2)) {
  try { check(path); } catch (error) { console.error(error.message); failed = true; }
}
if (failed) process.exitCode = 1;
