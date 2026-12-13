# Alight notes for coding agents

- Hard rule: code must never write to, move or delete files on the user's media volumes except through
  the `ops` module, which plans, asks the user, journals every step and supports undo.
  Indexing, metadata, thumbnails, transcodes and dedupe are read-only; their output goes to the library dir only.
- The one permanent deletion is emptying the quarantine (`purge.rs`, reached only through `ops`): planned and
  listed first, run only with `confirm_permanent_delete`, journaled, never resumed on its own, not undoable.
  It may only remove regular files inside `.alight-quarantine/<batch>/`. Do not add any other delete path,
  and never expose purge execution to MCP or AI tools.
- ExifTool is only invoked with read options. Never add `-overwrite_original`, `-w` or tag assignments.
- Paths in the DB are relative to the volume mount and use `/`; join with `alight_core::paths::join`.
- UI text is Chinese (zh-CN); code, comments and commit messages are English.
- Check the Windows build from Linux with `cargo check --target x86_64-pc-windows-gnu`.
