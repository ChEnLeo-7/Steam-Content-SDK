#!/usr/bin/env node
'use strict';

const fs = require('node:fs');
const path = require('node:path');
const { loadLock, verifyDirectory } = require('./provenance.js');

const root = path.resolve(__dirname, '../..');
const lock = loadLock(path.join(__dirname, 'schema-lock.json'));

async function download(url, destination) {
  const response = await fetch(url, { redirect: 'error' });
  if (!response.ok) {
    throw new Error(`download failed (${response.status}) for ${url}`);
  }
  fs.mkdirSync(path.dirname(destination), { recursive: true });
  fs.writeFileSync(destination, Buffer.from(await response.arrayBuffer()), { flag: 'wx' });
}

async function fetchInputs(outputRoot = path.join(root, 'target/schema-inputs')) {
  const sourceName = 'SteamTracking-Protobufs';
  const destination = path.join(outputRoot, sourceName, lock.source.commit);
  const staging = `${destination}.tmp-${process.pid}`;
  fs.rmSync(staging, { recursive: true, force: true });
  fs.mkdirSync(staging, { recursive: true });
  try {
    for (const file of lock.files) {
      const url = `${lock.source.canonicalRepositoryUrl.replace('github.com', 'raw.githubusercontent.com')}/${lock.source.commit}/${file.path}`;
      await download(url, path.join(staging, ...file.path.split('/')));
    }
    verifyDirectory(lock, staging);
    fs.rmSync(destination, { recursive: true, force: true });
    fs.renameSync(staging, destination);
  } catch (error) {
    fs.rmSync(staging, { recursive: true, force: true });
    throw error;
  }
  process.stdout.write(`verified ${lock.files.length} locked files at ${destination}\n`);
}

async function main() {
  const command = process.argv[2] || 'check-lock';
  if (command === 'check-lock') {
    process.stdout.write(`schema lock valid; ${lock.allowedSchemaPaths.length} schema paths approved\n`);
    return;
  }
  if (command === 'fetch') {
    await fetchInputs();
    return;
  }
  throw new Error(`usage: node tools/schema/fetch.js [check-lock|fetch]`);
}

if (require.main === module) {
  main().catch((error) => {
    process.stderr.write(`schema provenance failed: ${error.message}\n`);
    process.exitCode = 1;
  });
}

module.exports = { fetchInputs };
