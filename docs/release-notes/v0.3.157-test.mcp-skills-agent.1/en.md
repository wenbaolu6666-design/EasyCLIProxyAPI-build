# MCP and Skills agent management test build

- Adds local agent detection and one-click import to the existing MCP and Skills page while keeping create, edit, delete, import, and export.
- Keeps one central MCP or Skill entry with independent enable/disable switches for multiple detected agents.
- Syncs save, delete, and enable/disable changes to the selected agents; automatic import itself does not rewrite existing configurations.
- Fixes ZCode MCP detection, Claude Code configuration paths, Codex Skill toggling, and safe handling of shared Skills directories.

This build is for feature validation only and is not recommended as a formal upgrade.
