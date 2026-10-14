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


def evaluate_expression(expression: str, constants: dict[str, str] | None = None) -> int:
    value = normalize_expression(expression)
    if value.isdigit():
        return int(value)
    shift = re.fullmatch(r'(\d+)<<(\d+)', value)
    if shift:
        return int(shift.group(1)) << int(shift.group(2))
    if constants is not None and re.fullmatch(r'[A-Z][A-Z0-9_]+', value) and value in constants:
        return evaluate_expression(constants[value], constants)
    fail(f'unsupported constant expression in interface ledger: {expression}')


def screaming_snake(name: str) -> str:
    return re.sub(r'(?<!^)(?=[A-Z])', '_', name).upper()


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
        if evaluate_expression(rust_expression) != evaluate_expression(c_expression, header_constants):
            fail(f'ordinal value drift for {c_name}: Rust={rust_expression.strip()} C={c_expression}')
        covered_constants.add(c_name)

rust_statuses = {
    f'SC_STATUS_{screaming_snake(name)}': int(value)
    for name, value in re.findall(r'^\s*(\w+)\s*=\s*(-?\d+),', re.search(
        r'pub enum ScStatus \{([^}]*)\}', (FFI_ROOT / 'lib.rs').read_text(), flags=re.DOTALL
    ).group(1), flags=re.MULTILINE)
}
for c_name, rust_value in rust_statuses.items():
    if c_name not in header_constants or evaluate_expression(header_constants[c_name], header_constants) != rust_value:
        fail(f'Rust/C status drift: {c_name}')
    covered_constants.add(c_name)

session_text = (FFI_ROOT / 'session.rs').read_text()
state_match = re.search(r'fn state_ordinal\([^)]*\)[^{]*\{\s*match state \{([^}]*)\}', session_text, flags=re.DOTALL)
if not state_match:
    fail('cannot parse session state ordinal mapping')
for variant, value in re.findall(r'ConnectionState::(\w+)\s*=>\s*(\d+),', state_match.group(1)):
    c_name = f'SC_SESSION_STATE_{screaming_snake(variant)}'
    if c_name not in header_constants or evaluate_expression(header_constants[c_name], header_constants) != int(value):
        fail(f'Rust/C session-state drift: {c_name}')
    covered_constants.add(c_name)

player_aliases = {
    'SC_PLAYER_FIELD_VALUE': 'SC_WORKSHOP_FIELD_VALUE',
    'SC_PLAYER_FIELD_UNKNOWN': 'SC_WORKSHOP_FIELD_UNKNOWN',
    'SC_PLAYER_FIELD_UNSUPPORTED': 'SC_WORKSHOP_FIELD_UNSUPPORTED',
    'SC_PLAYER_FIELD_DENIED': 'SC_WORKSHOP_FIELD_DENIED',
}
for c_name, target in player_aliases.items():
    if c_name not in header_constants or evaluate_expression(header_constants[c_name], header_constants) != evaluate_expression(header_constants[target], header_constants):
        fail(f'player field alias drift: {c_name}')
    covered_constants.add(c_name)

major = LEDGER['abi']['major']
minor = LEDGER['abi']['minor']
rust_lib = (FFI_ROOT / 'lib.rs').read_text()
for name, expected in [('ABI_MAJOR', major), ('ABI_MINOR', minor)]:
    match = re.search(rf'(?:pub )?const {name}: u16 = (\d+);', rust_lib)
    if not match or int(match.group(1)) != expected:
        fail(f'Rust {name} does not match interface ledger')
    header_value = header_constants.get(f'SC_{name}')
    if header_value is None or evaluate_expression(header_value, header_constants) != expected:
        fail(f'C SC_{name} does not match interface ledger')
    covered_constants.add(f'SC_{name}')

uncovered_constants = sorted(set(header_constants) - covered_constants)
if uncovered_constants:
    fail(f'C enum constants lack a Rust/alias/version ledger mapping: {uncovered_constants}')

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
header_handles = set(re.findall(r'typedef uint64_t (sc_[a-z0-9_]+_handle);', HEADER))
handle_ledger = LEDGER['handles']
if set(handle_ledger) != header_handles:
    fail(f'handle ledger drift: header={sorted(header_handles)} ledger={sorted(handle_ledger)}')
if 'A successful create/open returns one owned handle.' not in api_doc or 'Release is explicit' not in api_doc:
    fail('public interface specification is missing the common owned-handle/release rule')
for handle, row in handle_ledger.items():
    if row.get('ownership') != 'owned' or not row.get('acquire') or not row.get('release'):
        fail(f'invalid handle ownership row: {handle}')
    for symbol in [*row['acquire'], row['release']]:
        if symbol not in symbols:
            fail(f'handle ownership symbol is not public: {handle}/{symbol}')
    release_decl = re.search(rf'\b{re.escape(row["release"])}\s*\(([^)]*)\)', HEADER)
    if not release_decl or handle not in release_decl.group(1):
        fail(f'handle release does not consume its handle type: {handle}/{row["release"]}')
    for symbol in row['acquire']:
        acquire_decl = re.search(rf'\b{re.escape(symbol)}\s*\(([^)]*)\)', HEADER, flags=re.DOTALL)
        if not acquire_decl or f'{handle}*' not in re.sub(r'\s+', '', acquire_decl.group(1)):
            fail(f'handle acquire does not return its handle type: {handle}/{symbol}')

def source_tree_text(path: Path, suffixes: set[str]) -> str:
    return '\n'.join(
        file.read_text(encoding='utf-8', errors='replace')
        for file in path.rglob('*')
        if file.is_file() and file.suffix in suffixes
    )


cpp_wrapper = HEADER.split('namespace sc {', 1)[1] if 'namespace sc {' in HEADER else ''
binding_sources = {
    'kotlinJni': source_tree_text(ROOT / 'bindings/android', {'.c', '.kt', '.java'}),
    'java': source_tree_text(ROOT / 'bindings/android', {'.c', '.kt', '.java'}),
    'node': source_tree_text(ROOT / 'bindings/node', {'.cc', '.js', '.ts'}),
    'cpp': cpp_wrapper,
    'csharp': source_tree_text(ROOT / 'bindings/dotnet', {'.cs'}),
}

statuses = {'complete', 'partial', 'not exposed'}
required_bindings = set(binding_sources)
required_families = {
    'engine-lifecycle', 'session', 'workshop', 'player-library', 'content-resolution',
    'manifest-files', 'download', 'range-stream', 'chunk-primitives', 'protocol-low-level',
}
if set(LEDGER['families']) != required_families:
    fail(f'binding-family coverage drift: expected={sorted(required_families)} actual={sorted(LEDGER["families"])}')
assigned_symbols: list[str] = []
for family, row in LEDGER['families'].items():
    if not family or set(row) != required_bindings | {'owner', 'symbols'}:
        fail(f'invalid binding-family ledger row: {family}')
    required_symbols = row['symbols']
    if len(required_symbols) != len(set(required_symbols)) or any(symbol not in symbols for symbol in required_symbols):
        fail(f'invalid public symbol set for binding family: {family}')
    assigned_symbols.extend(required_symbols)
    for binding, source in binding_sources.items():
        if row[binding] not in statuses:
            fail(f'invalid binding status for {family}/{binding}: {row[binding]}')
        exposed = [symbol for symbol in required_symbols if re.search(rf'\b{re.escape(symbol)}\b', source)]
        if not required_symbols:
            actual = 'not exposed'
        elif not exposed:
            actual = 'not exposed'
        elif len(exposed) == len(required_symbols):
            actual = 'complete'
        else:
            actual = 'partial'
        if row[binding] != actual:
            fail(
                f'binding-family status drift for {family}/{binding}: '
                f'ledger={row[binding]} source={actual} ({len(exposed)}/{len(required_symbols)} entry points)'
            )
    if any(row[binding] != 'complete' for binding in required_bindings) and not row['owner'].strip():
        fail(f'partial binding family has no owner/phase: {family}')

if len(assigned_symbols) != len(set(assigned_symbols)):
    duplicates = sorted({symbol for symbol in assigned_symbols if assigned_symbols.count(symbol) > 1})
    fail(f'public symbols must have one binding-family owner: {duplicates}')
if set(assigned_symbols) != set(symbols):
    fail(
        'binding-family public symbol coverage drift: '
        f'unassigned={sorted(set(symbols) - set(assigned_symbols))} '
        f'unknown={sorted(set(assigned_symbols) - set(symbols))}'
    )

print(
    'interface ledger passed: '
    f'ABI {major}.{minor}, {len(symbols)} symbols, {len(versioned_structs)} versioned structs, '
    f'{len(covered_constants)} public constants, {len(handle_ledger)} owned handle families, '
    f'{len(LEDGER["families"])} source-derived binding families with every symbol assigned once'
)
