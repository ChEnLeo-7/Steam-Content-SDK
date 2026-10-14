#!/usr/bin/env python3
from __future__ import annotations

import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
LEDGER = json.loads((ROOT / 'test-sources/native/abi/interface-ledger.json').read_text())
HEADER = (ROOT / 'bindings/cpp/include/sc/steam_content.h').read_text()
LAYOUT = (ROOT / 'test-sources/native/abi/abi_layout.c').read_text()
FFI_ROOT = ROOT / 'crates/sc-content-ffi/src'


def fail(message: str) -> None:
    raise SystemExit(message)


def normalize_expression(expression: str) -> str:
    value = re.sub(r'(?<=\d)[uUlL]+\b', '', expression)
    return re.sub(r'[\s()]', '', value)


def module_bodies() -> dict[str, str]:
    result: dict[str, str] = {}
    for path in FFI_ROOT.glob('*.rs'):
        text = path.read_text()
        for match in re.finditer(r'^pub mod (\w+) \{', text, flags=re.MULTILINE):
            depth = 1
            cursor = match.end()
            while cursor < len(text) and depth:
                depth += (text[cursor] == '{') - (text[cursor] == '}')
                cursor += 1
            if depth:
                fail(f'unclosed public ordinal module in {path}: {match.group(1)}')
            result[match.group(1)] = text[match.end():cursor - 1]
    return result


header_constants = {
    name: expression.strip()
    for name, expression in re.findall(r'^\s*(SC_[A-Z0-9_]+)\s*=\s*([^,]+),', HEADER, flags=re.MULTILINE)
}
modules = module_bodies()
module_map = LEDGER['ordinalModules']
if set(modules) != set(module_map):
    fail(f'ordinal module ledger drift: source={sorted(modules)} ledger={sorted(module_map)}')

covered_constants: set[str] = set()
for module, prefix in module_map.items():
    constants = re.findall(r'pub const (\w+):\s*\w+\s*=\s*([^;]+);', modules[module])
    if not constants:
        fail(f'ordinal module has no constants: {module}')
    for rust_name, rust_expression in constants:
        c_name = prefix + rust_name
        c_expression = header_constants.get(c_name)
        if c_expression is None:
            fail(f'C header is missing Rust ordinal {module}::{rust_name} ({c_name})')
        if normalize_expression(rust_expression) != normalize_expression(c_expression):
            fail(f'ordinal value drift for {c_name}: Rust={rust_expression.strip()} C={c_expression}')
        covered_constants.add(c_name)

major = LEDGER['abi']['major']
minor = LEDGER['abi']['minor']
rust_lib = (FFI_ROOT / 'lib.rs').read_text()
for name, expected in [('ABI_MAJOR', major), ('ABI_MINOR', minor)]:
    match = re.search(rf'(?:pub )?const {name}: u16 = (\d+);', rust_lib)
    if not match or int(match.group(1)) != expected:
        fail(f'Rust {name} does not match interface ledger')
    header_value = header_constants.get(f'SC_{name}')
    if header_value is None or int(normalize_expression(header_value)) != expected:
        fail(f'C SC_{name} does not match interface ledger')

symbols = [
    line for line in (ROOT / 'test-sources/native/abi/public-symbols.txt').read_text().splitlines()
    if line.startswith('sc_')
]
if len(symbols) != len(set(symbols)):
    fail('public symbol ledger must be unique')
symbols = sorted(symbols)
if len(symbols) != LEDGER['abi']['publicSymbolCount']:
    fail(f'public symbol count drift: expected {LEDGER["abi"]["publicSymbolCount"]}, got {len(symbols)}')
header_functions = sorted(set(re.findall(r'\b(sc_[a-z0-9_]+)\s*\(', HEADER)))
if header_functions != symbols:
    missing = sorted(set(symbols) - set(header_functions))
    extra = sorted(set(header_functions) - set(symbols))
    fail(f'C declaration/symbol ledger drift: missing={missing}, extra={extra}')

structs = re.findall(r'typedef struct\s+(sc_[a-z0-9_]+)\s*\{([^}]*)\}\s*\1\s*;', HEADER, flags=re.DOTALL)
versioned_structs = sorted(name for name, body in structs if re.search(r'\bstruct_size\s*;', body))
if not versioned_structs:
    fail('no versioned C structs found')
for name, body in structs:
    if name not in versioned_structs:
        continue
    if not re.match(r'\s*uint32_t\s+struct_size\s*;', body):
        fail(f'versioned struct does not place struct_size first: {name}')
    if f'sizeof({name})' not in LAYOUT:
        fail(f'ABI layout does not freeze versioned struct size: {name}')

api_doc = (ROOT / 'docs/PUBLIC_API_AND_BINDING_GUIDELINES.md').read_text()
for handle in re.findall(r'typedef uint64_t (sc_[a-z0-9_]+_handle);', HEADER):
    family = handle.removeprefix('sc_').removesuffix('_handle').replace('_', ' ')
    if handle not in LAYOUT and family not in api_doc.lower():
        fail(f'handle ownership coverage is not mechanically anchored: {handle}')

statuses = {'complete', 'partial', 'not exposed'}
required_bindings = {'kotlinJni', 'node', 'cpp', 'csharp', 'java'}
required_families = {
    'engine-lifecycle', 'session', 'workshop', 'player-library', 'content-resolution',
    'manifest-files', 'download', 'range-stream', 'protocol-low-level',
}
if set(LEDGER['families']) != required_families:
    fail(f'binding-family coverage drift: expected={sorted(required_families)} actual={sorted(LEDGER["families"])}')
for family, row in LEDGER['families'].items():
    if not family or set(row) != required_bindings | {'owner'}:
        fail(f'invalid binding-family ledger row: {family}')
    for binding in required_bindings:
        if row[binding] not in statuses:
            fail(f'invalid binding status for {family}/{binding}: {row[binding]}')
    if any(row[binding] != 'complete' for binding in required_bindings) and not row['owner'].strip():
        fail(f'partial binding family has no owner/phase: {family}')

print(
    'interface ledger passed: '
    f'ABI {major}.{minor}, {len(symbols)} symbols, {len(versioned_structs)} versioned structs, '
    f'{len(covered_constants)} Rust/C ordinals, {len(LEDGER["families"])} binding families'
)
