#!/usr/bin/env python3
"""Fail if frontends call non-allowed SpreadsheetSession/NotesSession methods directly.

Domain mutations must go through SpreadsheetSession::dispatch(Command::...)
or NotesSession::dispatch(NotesCommand::...) so undo/redo and P2P sync can
hook into command handling. Read/query/construct/dispatch APIs are allowlisted.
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

# Allowed direct calls on session/notes receivers from frontends.
# Keep this as an allowlist: new session methods must be intentionally classified.
ALLOWED = {
    # construction / lifecycle / command boundary
    "new",
    "open",
    "dispatch",
    # spreadsheet read/query APIs
    "state",
    "with_state",
    "table_id",
    "active_view_id",
    "selected_column",
    "selected_row",
    "column_heading",
    "column_schema",
    "desired_column_widths",
    "displayed_cell",
    "is_selected",
    "path_prompt_label",
    "active_view_name",
    "tables",
    "cells",
    "column_editor",
    "active_table_name",
    "has_command_step",
    "palette_or_step_open",
    "input_mode",
    "workspace_dir",
    "next_view_name",
    "theme_request",
    "snapshot_table",
    "active_backend_sync",
    "path_prompt",
    # notes read/query APIs
    "notes",
    "selected_note",
    "selected_uid",
    "note_count",
    "visible_notes",
    "visible_note_id_at",
    "visible_note_count",
    "note_summaries",
    "next_note_name",
    "transclusion_for_name",
    "active_line_range",
    "displayed_source",
    "draft_body",
    "media_path",
    "first_note_link_target",
    "note_source",
    "draft_line",
    "last_opened_note",
    "body_line_offset",
    "workspace_root",
    "is_dirty",
    # common Rust/utility methods (not session mutators)
    "clone",
    "as_ref",
    "to_string",
    "into",
}

# Match direct session/notes receiver (not `app.notes...` / `foo.session...` chains).
CALL_RE = re.compile(
    r"(?<![.\w])(?:self\.session|this\.session|self\.notes|this\.notes|session|notes)\s*\.\s*([A-Za-z_][A-Za-z0-9_]*)\s*\("
)


def main() -> int:
    bad: list[str] = []
    for base in FRONTENDS:
        if not base.exists():
            continue
        for path in sorted(base.rglob("*.rs")):
            in_tests = False
            for lineno, line in enumerate(path.read_text().splitlines(), 1):
                stripped = line.strip()
                if stripped.startswith("#[cfg(test)]"):
                    in_tests = True
                if in_tests:
                    continue
                if stripped.startswith("//"):
                    continue
                for m in CALL_RE.finditer(line):
                    name = m.group(1)
                    if name not in ALLOWED:
                        rel = path.relative_to(ROOT)
                        bad.append(
                            f"{rel}:{lineno}: non-allowlisted session call `{name}()`; use dispatch() for mutations or add a read API to the allowlist"
                        )
    if bad:
        print("command-dispatch check failed:\n", file=sys.stderr)
        for item in bad:
            print(item, file=sys.stderr)
        print(
            "\nUse SpreadsheetSession::dispatch(Command::...) / NotesSession::dispatch(NotesCommand::...) for mutations.",
            file=sys.stderr,
        )
        return 1
    print("command-dispatch check passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
