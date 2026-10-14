#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${repo_root}"

python3 - <<'PY'
from pathlib import Path
import re
import subprocess

root = Path('.')
specs = [
    Path('docs/PRODUCT_REQUIREMENTS.md'),
    Path('docs/SDK_USE_CASES.md'),
    Path('docs/TECH_STACK.md'),
    Path('docs/PUBLIC_API_AND_BINDING_GUIDELINES.md'),
    Path('docs/ARCHITECTURE_AND_DATA_FLOW.md'),
    Path('docs/IMPLEMENTATION_PLAN.md'),
]
required = [Path('AGENTS.md'), Path('LESSONS.md'), Path('progress.md'), *specs]
missing = [str(path) for path in required if not path.is_file()]
if missing:
    raise SystemExit(f"missing required Agent knowledge files: {', '.join(missing)}")
if Path('docs/zh-CN').exists():
    raise SystemExit('translated specification mirrors are forbidden; update the six English specifications only')

tracked = set(subprocess.check_output(['git', 'ls-files'], text=True).splitlines())
untracked_required = [str(path) for path in required if str(path) not in tracked]
if untracked_required:
    raise SystemExit(f"required Agent knowledge files are not tracked by Git: {', '.join(untracked_required)}")

plan = Path('docs/IMPLEMENTATION_PLAN.md').read_text(encoding='utf-8')
for marker in ('## Current execution state', '**Active item:**', '**Next item after', '**Current blockers:**'):
    if marker not in plan:
        raise SystemExit(f'implementation plan is missing execution marker: {marker}')
if 'English/Chinese specifications' in plan:
    raise SystemExit('implementation plan still references removed Chinese specification mirrors')

broken = []
for path in root.rglob('*.md'):
    if any(part in {'.git', 'target'} for part in path.parts):
        continue
    text = path.read_text(encoding='utf-8', errors='replace')
    for match in re.finditer(r'\[[^\]]*\]\(([^)]+)\)', text):
        target = match.group(1).split('#', 1)[0]
        if not target or '://' in target or target.startswith('mailto:'):
            continue
        if not (path.parent / target).resolve().exists():
            broken.append(f'{path}: {target}')
if broken:
    raise SystemExit('broken local Markdown links:\n' + '\n'.join(broken))

print('documentation integrity passed: six tracked specifications, Agent rules, lessons, progress, active pointer, and local links')
PY
