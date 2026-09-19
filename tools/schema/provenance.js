'use strict';

const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');

const EXACT_COMMIT = /^[0-9a-f]{40}$/u;
const SHA256 = /^[0-9a-f]{64}$/u;
const SAFE_SEGMENT = /^[A-Za-z0-9._-]+$/u;
const ROLES = new Set(['provenance', 'schema']);
const PROVENANCE_PATHS = new Set(['LICENSE', 'README.md']);

function sha256(bytes) {
  return crypto.createHash('sha256').update(bytes).digest('hex');
}

function assertSafePath(candidate) {
  if (typeof candidate !== 'string' || candidate.length === 0 || candidate.includes('\\')) {
    throw new Error(`unsafe path: ${JSON.stringify(candidate)}`);
  }
  if (path.posix.isAbsolute(candidate)) {
    throw new Error(`unsafe path: ${candidate}`);
  }
  const segments = candidate.split('/');
  if (segments.some((segment) => segment === '' || segment === '.' || segment === '..' || !SAFE_SEGMENT.test(segment))) {
    throw new Error(`unsafe path: ${candidate}`);
  }
  return candidate;
}

function resolveSchemaImport(sourcePath, importedPath, approvedSchemas) {
  assertSafePath(importedPath);
  if (!importedPath.endsWith('.proto')) {
    throw new Error(`schema import is not a .proto file: ${sourcePath} -> ${importedPath}`);
  }
  const candidates = [
    path.posix.normalize(path.posix.join(path.posix.dirname(sourcePath), importedPath)),
    importedPath,
  ];
  return candidates.find((candidate) => approvedSchemas.has(candidate));
}

function parseImports(bytes) {
  const source = bytes.toString('utf8');
  return [...source.matchAll(/^\s*import(?:\s+(?:public|weak))?\s+"([^"]+)"\s*;/gmu)].map(
    (match) => match[1],
  );
}

function validateLock(lock) {
  if (lock.formatVersion !== 1) {
    throw new Error('unsupported schema lock formatVersion');
  }
  const source = lock.source || {};
  if (source.canonicalRepositoryUrl !== 'https://github.com/SteamTracking/Protobufs') {
    throw new Error('unexpected canonical repository URL');
  }
  if (!EXACT_COMMIT.test(source.commit || '')) {
    throw new Error('source commit must be an exact lowercase 40-hex object ID');
  }
  if (!/^\d{4}-\d{2}-\d{2}$/u.test(source.retrievalDate || '')) {
    throw new Error('retrievalDate must be YYYY-MM-DD');
  }
  if (typeof source.extractionMechanismNote !== 'string' || source.extractionMechanismNote.length === 0) {
    throw new Error('extraction mechanism note is required');
  }
  if (lock.legalStatus !== 'blocked') {
    throw new Error('schema legalStatus must remain blocked until formal release review');
  }
  if (!['owner-approved-development-public-source'].includes(lock.policyStatus)) {
    throw new Error('schema policyStatus must record the owner-approved development route');
  }
  if (!Array.isArray(lock.allowedSchemaPaths) || !Array.isArray(lock.files)) {
    throw new Error('allowedSchemaPaths and files must be arrays');
  }

  const approvedSchemas = new Set();
  for (const schemaPath of lock.allowedSchemaPaths) {
    assertSafePath(schemaPath);
    if (!schemaPath.endsWith('.proto')) {
      throw new Error(`approved schema is not a .proto file: ${schemaPath}`);
    }
    if (approvedSchemas.has(schemaPath)) {
      throw new Error(`duplicate approved schema path: ${schemaPath}`);
    }
    approvedSchemas.add(schemaPath);
  }

  const declaredFiles = new Map();
  for (const file of lock.files) {
    assertSafePath(file.path);
    if (!ROLES.has(file.role)) {
      throw new Error(`invalid role for ${file.path}`);
    }
    if (file.role === 'provenance' && !PROVENANCE_PATHS.has(file.path)) {
      throw new Error(`unapproved provenance path: ${file.path}`);
    }
    if (file.path.endsWith('.proto') && file.role !== 'schema') {
      throw new Error(`protocol schema must use the schema role: ${file.path}`);
    }
    if (!SHA256.test(file.sha256 || '')) {
      throw new Error(`invalid SHA-256 for ${file.path}`);
    }
    if (declaredFiles.has(file.path)) {
      throw new Error(`duplicate declared file: ${file.path}`);
    }
    declaredFiles.set(file.path, file);
    const approved = approvedSchemas.has(file.path);
    if ((file.role === 'schema') !== approved) {
      throw new Error(`schema declaration/allowlist mismatch: ${file.path}`);
    }
    if (file.role === 'schema') {
      if (!Array.isArray(file.imports)) {
        throw new Error(`schema imports are required: ${file.path}`);
      }
      for (const importedPath of file.imports) {
        if (!resolveSchemaImport(file.path, importedPath, approvedSchemas)) {
          throw new Error(`schema import is outside the approved closure: ${file.path} -> ${importedPath}`);
        }
      }
    }
  }

  for (const schemaPath of approvedSchemas) {
    if (!declaredFiles.has(schemaPath)) {
      throw new Error(`approved schema is undeclared: ${schemaPath}`);
    }
  }
  const license = lock.license || {};
  assertSafePath(license.path);
  if (license.declared !== 'Unlicense') {
    throw new Error('candidate license declaration must be Unlicense');
  }
  if (!SHA256.test(license.sha256 || '')) {
    throw new Error('invalid license SHA-256');
  }
  const expectedLicenseUrl = `${source.canonicalRepositoryUrl.replace('github.com', 'raw.githubusercontent.com')}/${source.commit}/${license.path}`;
  if (license.url !== expectedLicenseUrl) {
    throw new Error('license URL is not pinned to the canonical repository and exact commit');
  }
  const licenseFile = declaredFiles.get(license.path);
  if (!licenseFile || licenseFile.role !== 'provenance' || licenseFile.sha256 !== license.sha256) {
    throw new Error('license metadata does not match the declared provenance file');
  }
  return lock;
}

function verifyDirectory(lock, directory) {
  validateLock(lock);
  const expected = new Map(lock.files.map((file) => [file.path, file.sha256]));
  const actual = [];

  function visit(current, relativeDirectory = '') {
    for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
      if (entry.isSymbolicLink()) {
        throw new Error(`symbolic links are not allowed: ${path.posix.join(relativeDirectory, entry.name)}`);
      }
      const relative = path.posix.join(relativeDirectory, entry.name);
      if (entry.isDirectory()) {
        visit(path.join(current, entry.name), relative);
      } else if (entry.isFile()) {
        actual.push(relative);
      } else {
        throw new Error(`unsupported directory entry: ${relative}`);
      }
    }
  }

  visit(directory);
  actual.sort();
  const undeclared = actual.filter((file) => !expected.has(file));
  if (undeclared.length > 0) {
    throw new Error(`undeclared files: ${undeclared.join(', ')}`);
  }
  const missing = [...expected.keys()].filter((file) => !actual.includes(file));
  if (missing.length > 0) {
    throw new Error(`missing declared files: ${missing.join(', ')}`);
  }
  for (const [file, expectedHash] of expected) {
    const bytes = fs.readFileSync(path.join(directory, ...file.split('/')));
    const actualHash = sha256(bytes);
    if (actualHash !== expectedHash) {
      throw new Error(`SHA-256 mismatch for ${file}: expected ${expectedHash}, got ${actualHash}`);
    }
    const metadata = lock.files.find((entry) => entry.path === file);
    if (metadata.role === 'schema') {
      const actualImports = parseImports(bytes).sort();
      const declaredImports = [...metadata.imports].sort();
      if (JSON.stringify(actualImports) !== JSON.stringify(declaredImports)) {
        throw new Error(`schema import closure mismatch for ${file}`);
      }
      for (const importedPath of actualImports) {
        if (!resolveSchemaImport(file, importedPath, new Set(lock.allowedSchemaPaths))) {
          throw new Error(`schema import is outside the approved closure: ${file} -> ${importedPath}`);
        }
      }
    }
  }
  const licenseText = fs.readFileSync(path.join(directory, ...lock.license.path.split('/')), 'utf8');
  if (!licenseText.startsWith('This is free and unencumbered software released into the public domain.')) {
    throw new Error('license content does not match the declared Unlicense text');
  }
}

function loadLock(lockPath) {
  return validateLock(JSON.parse(fs.readFileSync(lockPath, 'utf8')));
}

module.exports = { assertSafePath, loadLock, parseImports, sha256, validateLock, verifyDirectory };
