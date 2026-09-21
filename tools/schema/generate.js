#!/usr/bin/env node
'use strict';

const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const { assertSafePath, loadLock, sha256, verifyDirectory } = require('./provenance.js');

const root = path.resolve(__dirname, '../..');
const schemaLockPath = path.join(__dirname, 'schema-lock.json');
const generatorLockPath = path.join(__dirname, 'generator-lock.json');

function loadGeneratorLock() {
  const lock = JSON.parse(fs.readFileSync(generatorLockPath, 'utf8'));
  if (lock.formatVersion !== 1 || lock.generator?.name !== 'sc-schema-codegen' || lock.generator?.version !== 1) {
    throw new Error('unsupported schema generator lock');
  }
  if (lock.generator.node !== process.versions.node) {
    throw new Error(`schema generator requires Node ${lock.generator.node}, got ${process.versions.node}`);
  }
  if (lock.generator.runtime !== 'sc-proto-bounded-codec-v1') {
    throw new Error('unexpected generated protobuf runtime');
  }
  assertSafePath(lock.generator.entrypoint);
  const entrypoint = path.join(root, ...lock.generator.entrypoint.split('/'));
  if (sha256(fs.readFileSync(entrypoint)) !== lock.generator.sha256) {
    throw new Error('schema generator hash does not match generator-lock.json');
  }
  if (!Array.isArray(lock.units) || lock.units.length === 0) {
    throw new Error('schema generation units are required');
  }
  for (const unit of lock.units) {
    assertSafePath(unit.schemaPath);
    // A unit names the messages and enums it wants from one schema file; a file may contribute one or the
    // other, but not neither.
    const messages = Array.isArray(unit.messages) ? unit.messages : [];
    const enums = Array.isArray(unit.enums) ? unit.enums : [];
    if (messages.length === 0 && enums.length === 0) {
      throw new Error(`schema generation unit selects nothing: ${unit.schemaPath}`);
    }
  }
  assertSafePath(lock.output.path);
  if (!/^[0-9a-f]{64}$/u.test(lock.output.sha256 || '')) {
    throw new Error('generated output SHA-256 is invalid');
  }
  return lock;
}

function findMessageBody(source, messageName) {
  const pattern = new RegExp(`\\bmessage\\s+${messageName}\\s*\\{`, 'u');
  const match = pattern.exec(source);
  if (!match) {
    throw new Error(`message not found: ${messageName}`);
  }
  const start = source.indexOf('{', match.index) + 1;
  const end = findMatchingBrace(source, start - 1);
  return source.slice(start, end);
}

function parseMessage(source, messageName) {
  const cleaned = stripComments(source);
  const body = findMessageBody(cleaned, messageName);
  return parseMessageBody(body, messageName);
}

function parseMessageBody(body, messageName) {
  const topLevelBody = stripNestedBlocks(body);
  const fields = [];
  const fieldPattern = /^\s*(optional|required|repeated)\s+([.A-Za-z0-9_]+)\s+([A-Za-z0-9_]+)\s*=\s*(\d+)\s*(?:\[[^\]]*\])?\s*;/gmu;
  for (const match of topLevelBody.matchAll(fieldPattern)) {
    fields.push({ label: match[1], type: match[2], name: match[3], number: Number(match[4]) });
  }
  if (fields.length === 0) {
    throw new Error(`message has no parseable fields: ${messageName}`);
  }
  const numbers = new Set();
  for (const field of fields) {
    if (!Number.isSafeInteger(field.number) || field.number <= 0 || numbers.has(field.number)) {
      throw new Error(`invalid or duplicate field number in ${messageName}`);
    }
    numbers.add(field.number);
  }
  return fields;
}

function stripComments(source) {
  let output = '';
  let inString = false;
  let escaped = false;
  let inLineComment = false;
  let inBlockComment = false;
  for (let index = 0; index < source.length; index += 1) {
    const character = source[index];
    const next = source[index + 1];
    if (inLineComment) {
      if (character === '\n') {
        inLineComment = false;
        output += character;
      }
      continue;
    }
    if (inBlockComment) {
      if (character === '*' && next === '/') {
        inBlockComment = false;
        index += 1;
      } else if (character === '\n') {
        output += character;
      }
      continue;
    }
    if (inString) {
      output += character;
      if (escaped) {
        escaped = false;
      } else if (character === '\\') {
        escaped = true;
      } else if (character === '"') {
        inString = false;
      }
      continue;
    }
    if (character === '"') {
      inString = true;
      output += character;
    } else if (character === '/' && next === '/') {
      inLineComment = true;
      index += 1;
    } else if (character === '/' && next === '*') {
      inBlockComment = true;
      index += 1;
    } else {
      output += character;
    }
  }
  return output;
}

function findMatchingBrace(source, openIndex) {
  let depth = 1;
  let inString = false;
  let escaped = false;
  for (let index = openIndex + 1; index < source.length; index += 1) {
    const character = source[index];
    if (inString) {
      if (escaped) {
        escaped = false;
      } else if (character === '\\') {
        escaped = true;
      } else if (character === '"') {
        inString = false;
      }
      continue;
    }
    if (character === '"') {
      inString = true;
    } else if (character === '{') {
      depth += 1;
    } else if (character === '}') {
      depth -= 1;
    }
    if (depth === 0) return index;
  }
  throw new Error('unterminated message block');
}

function findNestedMessages(body) {
  const messages = [];
  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let index = 0; index < body.length; index += 1) {
    if (inString) {
      if (escaped) {
        escaped = false;
      } else if (body[index] === '\\') {
        escaped = true;
      } else if (body[index] === '"') {
        inString = false;
      }
      continue;
    }
    if (body[index] === '"') {
      inString = true;
      continue;
    }
    if (body[index] === '{') {
      depth += 1;
      continue;
    }
    if (body[index] === '}') {
      depth -= 1;
      continue;
    }
    if (depth !== 0 || !body.startsWith('message', index)) continue;
    const previous = body[index - 1];
    const afterKeyword = body[index + 'message'.length];
    if ((previous && /[A-Za-z0-9_]/u.test(previous)) || (afterKeyword && /[A-Za-z0-9_]/u.test(afterKeyword))) {
      continue;
    }
    const match = /^message\s+([A-Za-z0-9_]+)\s*\{/u.exec(body.slice(index));
    if (!match) continue;
    const openIndex = index + match[0].lastIndexOf('{');
    const closeIndex = findMatchingBrace(body, openIndex);
    messages.push({
      name: match[1],
      body: body.slice(openIndex + 1, closeIndex),
    });
    index = closeIndex;
  }
  return messages;
}

/// Collects one enum's members, in declaration order.
///
/// Enums are emitted as constants for the same reason messages are: a member's number is protocol input, and
/// writing it by hand is exactly what a locked schema exists to avoid.
function parseEnum(source, enumName) {
  const cleaned = stripComments(source);
  const pattern = new RegExp(`\\benum\\s+${enumName}\\s*\\{`, 'u');
  const match = pattern.exec(cleaned);
  if (!match) {
    throw new Error(`enum not found: ${enumName}`);
  }
  const start = cleaned.indexOf('{', match.index) + 1;
  const end = findMatchingBrace(cleaned, start - 1);
  const body = cleaned.slice(start, end);
  const members = [];
  const memberPattern = /^\s*([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(-?\d+)\s*;/gmu;
  for (const member of body.matchAll(memberPattern)) {
    members.push({ name: member[1], value: Number(member[2]) });
  }
  if (members.length === 0) {
    throw new Error(`enum has no parseable members: ${enumName}`);
  }
  return members;
}

function collectMessageDefinitions(source, messageName) {
  const cleaned = stripComments(source);
  const definitions = [];
  const visit = (name, fullName, body) => {
    definitions.push({ name, fullName, body });
    for (const nested of findNestedMessages(body)) {
      visit(nested.name, `${fullName}.${nested.name}`, nested.body);
    }
  };
  visit(messageName, messageName, findMessageBody(cleaned, messageName));
  return definitions;
}

function stripNestedBlocks(body) {
  let depth = 0;
  let inString = false;
  let escaped = false;
  let output = '';
  for (const character of body) {
    if (inString) {
      if (depth === 0) output += character;
      if (escaped) {
        escaped = false;
      } else if (character === '\\') {
        escaped = true;
      } else if (character === '"') {
        inString = false;
      }
      continue;
    }
    if (character === '"') {
      inString = true;
      if (depth === 0) output += character;
    } else if (character === '{') {
      depth += 1;
    } else if (character === '}') {
      depth -= 1;
      if (depth < 0) throw new Error('unterminated nested message block');
    } else if (depth === 0) {
      output += character;
    }
  }
  if (depth !== 0) throw new Error('unterminated nested message block');
  return output;
}

function rustIdentifier(value) {
  return value
    .replace(/([a-z0-9])([A-Z])/gu, '$1_$2')
    .replace(/^CMsg/u, 'C_Msg')
    .replace(/^CAuthentication/u, 'C_Authentication')
    .replace(/[^A-Za-z0-9]+/gu, '_')
    .replace(/^_+|_+$/gu, '')
    .toLowerCase();
}

function generateOutput(schemaLock, generatorLock, inputRoot) {
  const lines = [
    '// @generated by tools/schema/generate.js; DO NOT EDIT.',
    `// Schema source: ${schemaLock.source.canonicalRepositoryUrl}@${schemaLock.source.commit}`,
    `// Generator: ${generatorLock.generator.name} v${generatorLock.generator.version}; runtime: ${generatorLock.generator.runtime}`,
    '',
    '#![allow(clippy::doc_markdown)]',
    '',
    '/// One field read directly from an approved, hash-locked protobuf schema.',
    '#[derive(Clone, Copy, Debug, Eq, PartialEq)]',
    'pub struct FieldDescriptor {',
    "    pub name: &'static str,",
    '    pub number: u32,',
    "    pub proto_type: &'static str,",
    "    pub label: &'static str,",
    '}',
    '',
  ];
  const generatedModules = new Set();

  for (const unit of generatorLock.units) {
    if (!schemaLock.allowedSchemaPaths.includes(unit.schemaPath)) {
      throw new Error(`generation unit is outside the approved schema closure: ${unit.schemaPath}`);
    }
    const source = fs.readFileSync(path.join(inputRoot, ...unit.schemaPath.split('/')), 'utf8');
    for (const messageName of unit.messages || []) {
      for (const definition of collectMessageDefinitions(source, messageName)) {
        const fields = parseMessageBody(definition.body, definition.fullName);
        const moduleName = rustIdentifier(definition.fullName);
        if (generatedModules.has(moduleName)) {
          throw new Error(`generated module identifier collision: ${moduleName}`);
        }
        generatedModules.add(moduleName);
        lines.push(`/// Fields generated from \`${definition.fullName}\` in \`${unit.schemaPath}\`.`);
        lines.push(`pub mod ${moduleName} {`);
      lines.push('    use super::FieldDescriptor;');
      lines.push('');
      for (const field of fields) {
        lines.push(`    pub const ${field.name.toUpperCase()}: u32 = ${field.number};`);
      }
      lines.push('');
      lines.push(`    pub const FIELDS: [FieldDescriptor; ${fields.length}] = [`);
      for (const field of fields) {
        lines.push('        FieldDescriptor {');
        lines.push(`            name: "${field.name}",`);
        lines.push(`            number: ${field.number},`);
        lines.push(`            proto_type: "${field.type}",`);
        lines.push(`            label: "${field.label}",`);
        lines.push('        },');
      }
      lines.push('    ];');
      lines.push('}');
      lines.push('');
      }
    }
  }
  for (const unit of generatorLock.units) {
    for (const enumName of unit.enums || []) {
      const members = parseEnum(
        fs.readFileSync(path.join(inputRoot, ...unit.schemaPath.split('/')), 'utf8'),
        enumName
      );
      const moduleName = rustIdentifier(enumName);
      if (generatedModules.has(moduleName)) {
        throw new Error(`generated module identifier collision: ${moduleName}`);
      }
      generatedModules.add(moduleName);
      lines.push(`/// Members generated from \`${enumName}\` in \`${unit.schemaPath}\`.`);
      lines.push(`pub mod ${moduleName} {`);
      for (const member of members) {
        lines.push(`    pub const ${member.name.toUpperCase()}: i32 = ${member.value};`);
      }
      lines.push('}');
      lines.push('');
    }
  }
  const unformatted = `${lines.join('\n')}\n`;
  const version = spawnSync('rustfmt', ['--version'], { encoding: 'utf8' });
  if (version.status !== 0 || version.stdout.trim() !== generatorLock.generator.rustfmt) {
    throw new Error(`schema generator requires ${generatorLock.generator.rustfmt}`);
  }
  const formatted = spawnSync('rustfmt', ['--edition', '2021', '--emit', 'stdout'], {
    encoding: 'utf8',
    input: unformatted,
    maxBuffer: 4 * 1024 * 1024,
  });
  if (formatted.status !== 0) {
    throw new Error(`rustfmt failed: ${formatted.stderr.trim()}`);
  }
  return formatted.stdout;
}

function inputRootFor(schemaLock) {
  return path.join(root, 'target/schema-inputs/SteamTracking-Protobufs', schemaLock.source.commit);
}

function writeGeneratorLock(lock) {
  fs.writeFileSync(generatorLockPath, `${JSON.stringify(lock, null, 2)}\n`);
}

function main() {
  const command = process.argv[2] || 'check';
  const schemaLock = loadLock(schemaLockPath);
  const generatorLock = loadGeneratorLock();
  const outputPath = path.join(root, ...generatorLock.output.path.split('/'));
  const actualOutputHash = fs.existsSync(outputPath) ? sha256(fs.readFileSync(outputPath)) : null;
  if (actualOutputHash !== generatorLock.output.sha256 && command !== 'generate') {
    throw new Error('generated schema output hash does not match generator-lock.json');
  }

  const inputRoot = inputRootFor(schemaLock);
  if (command === 'check') {
    if (fs.existsSync(inputRoot)) {
      verifyDirectory(schemaLock, inputRoot);
      const expected = generateOutput(schemaLock, generatorLock, inputRoot);
      if (fs.readFileSync(outputPath, 'utf8') !== expected) {
        throw new Error('generated schema output is stale; run node tools/schema/generate.js generate');
      }
      process.stdout.write('schema generator and committed output verified by regeneration\n');
    } else {
      process.stdout.write('schema generator and committed output hashes verified; fetched inputs not present\n');
    }
    return;
  }
  if (command === 'generate') {
    verifyDirectory(schemaLock, inputRoot);
    const output = generateOutput(schemaLock, generatorLock, inputRoot);
    fs.mkdirSync(path.dirname(outputPath), { recursive: true });
    fs.writeFileSync(outputPath, output);
    generatorLock.output.sha256 = sha256(output);
    writeGeneratorLock(generatorLock);
    process.stdout.write(`generated ${generatorLock.output.path}\n`);
    return;
  }
  throw new Error('usage: node tools/schema/generate.js [check|generate]');
}

if (require.main === module) {
  try {
    main();
  } catch (error) {
    process.stderr.write(`schema generation failed: ${error.message}\n`);
    process.exitCode = 1;
  }
}

module.exports = {
  collectMessageDefinitions,
  findMessageBody,
  generateOutput,
  parseMessage,
  rustIdentifier,
  stripNestedBlocks,
};
