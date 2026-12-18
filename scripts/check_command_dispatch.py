#!/usr/bin/env python3
"""Fail if frontends call SpreadsheetSession/NotesSession mutators directly.

Domain mutations must go through SpreadsheetSession::dispatch(Command::...)
or NotesSession::dispatch(NotesCommand::...) so undo/redo and P2P sync can
hook into command handling. Read/query methods and constructors are fine.
"""
from __future__ import annotations

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
FRONTENDS = [
    ROOT / "sheetah-tui/src",
    ROOT / "sheetah-gpui/src",
    ROOT / "sheetah-parallax/src",
]

# Direct mutator calls that must not appear outside sheetah-model.
# Keep this list tight and intentional; add names when a new mutating session
# method is introduced.
FORBIDDEN = [
    # spreadsheet mutators
    "set_edit_draft",
    "set_rename_draft",
    "set_view_rename_draft",
    "set_column_editor_name",
    "set_path_draft",
    "set_palette_query",
    "set_tag_filter_draft",
    "set_command_step_draft",
    "begin_column_editor",
    "begin_rename",
    "begin_view_rename",
    "begin_import_csv",
    "begin_export_csv",
    "begin_filter",
    "begin_tag_filter",
    "begin_command_palette",
    "begin_multi_step",
    "commit_column_editor",
    "commit_view_rename",
    "commit_rename",
    "commit_edit",
    "create_table",
    "create_view",
    "delete_view",
    "select_view",
    "delete_table",
    "delete_row",
    "delete_column",
    "insert_row_at",
    "insert_column_at",
    "move_column",
    "add_row",
    "add_column",
    "select_cell",
    "start_edit",
    "push_edit_char",
    "pop_edit_char",
    "push_path_char",
    "push_filter_char",
    "push_palette_char",
    "cycle_column_editor_kind",
    "select_column_editor_kind",
    "take_theme_request",
    # notes mutators
    "set_draft",
    "insert_text",
    "backspace",
    "move_cursor",
    "cursor_to_line",
    "ensure_editing",
    "begin_search",
    "rename_note",
    "create_note",
    "delete_note",
    "restore_note",
    "run_search",
]

# Matches session/notes receiver followed by a forbidden method call.
# Intentionally narrow to avoid false positives on UI helper methods.
CALL_RE = re.compile(
    r"\b(?:session|notes|spreadsheet|sheet)\s*\.\s*([A-Za-z_][A-Za-z0-9_]*)\s*\("
)


def main() -> int:
    bad: list[str] = []
    forbidden = set(FORBIDDEN)
    for base in FRONTENDS:
        if not base.exists():
            continue
        for path in sorted(base.rglob("*.rs")):
            for lineno, line in enumerate(path.read_text().splitlines(), 1):
                stripped = line.strip()
                if stripped.startswith("//"):
                    continue
                for m in CALL_RE.finditer(line):
                    name = m.group(1)
                    if name in forbidden:
                        rel = path.relative_to(ROOT)
                        bad.append(
                            f"{rel}:{lineno}: direct mutator call `{name}()`; dispatch a command instead"
                        )
    if bad:
        print("command-dispatch check failed:\n", file=sys.stderr)
        for item in bad:
            print(item, file=sys.stderr)
        print(
            "\nUse SpreadsheetSession::dispatch(Command::...) / NotesSession::dispatch(NotesCommand::...).",
            file=sys.stderr,
        )
        return 1
    print("command-dispatch check passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
