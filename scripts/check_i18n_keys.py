#!/usr/bin/env python3
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EN = ROOT / 'assets/i18n/en.json'
I18N_RS = ROOT / 'sheetah-model/src/i18n.rs'

def main() -> int:
    errors = []
    try:
        data = json.loads(EN.read_text())
    except Exception as e:
        print(f'i18n: failed to read {EN}: {e}', file=sys.stderr)
        return 1
    if not isinstance(data, dict):
        errors.append('en.json must be a JSON object')
        data = {}
    for k, v in data.items():
        if not isinstance(k, str) or not isinstance(v, str):
            errors.append(f'key/value must be strings: {k!r}')
        elif not k:
            errors.append('empty key')
        elif not v:
            errors.append(f'empty value for key {k}')

    rs = I18N_RS.read_text()
    all_block = re.search(r'pub const ALL: &\[&str\] = &\[(.*?)\];', rs, re.S)
    if not all_block:
        errors.append('could not find i18n::keys::ALL in i18n.rs')
        all_keys = []
    else:
        all_keys = re.findall(r'([A-Z0-9_]+)\s*,', all_block.group(1))
        # resolve const names to string values
        resolved = []
        for name in all_keys:
            m = re.search(rf'pub const {re.escape(name)}: &str\s*=\s*"([^"]+)";', rs)
            if not m:
                errors.append(f'ALL references unknown const {name}')
            else:
                resolved.append(m.group(1))
        all_keys = resolved

    en_keys = set(data.keys())
    all_set = set(all_keys)
    for k in all_keys:
        if k not in en_keys:
            errors.append(f'missing en.json key for i18n::keys::ALL: {k}')
    for k in sorted(en_keys - all_set):
        # command labels are dynamic by palette id
        if k.startswith('cmd.') and k.endswith('.label'):
            continue
        if k.startswith('status.'):
            continue
        if k.startswith('flow.') and (k.endswith('.title') or k.endswith('.prompt')):
            continue
        errors.append(f'en.json has key not listed in i18n::keys::ALL: {k}')

    # ensure each palette command has a label key
    cmd_rs = (ROOT / 'sheetah-model/src/command.rs').read_text()
    cmd_ids = re.findall(r'id: "([^"]+)",\s*\n\s*label:', cmd_rs)
    for cid in cmd_ids:
        k = f'cmd.{cid}.label'
        if k not in en_keys:
            errors.append(f'missing en.json key for palette command: {k}')

    if errors:
        print('i18n key check failed:', file=sys.stderr)
        for e in errors:
            print(f' - {e}', file=sys.stderr)
        return 1
    print(f'i18n key check ok ({len(all_keys)} static keys, {len(cmd_ids)} command labels)')
    return 0

if __name__ == '__main__':
    raise SystemExit(main())
