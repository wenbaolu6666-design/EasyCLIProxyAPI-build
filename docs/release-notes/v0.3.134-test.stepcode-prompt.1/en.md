## Added

- **System prompt editor support for StepCode**: Added the "System prompt · Edit prompt" card to StepCode in both the full Agents page and embedded Easy Mode, supporting agent defaults, per-model overrides, and replace/prepend/append rewrite modes.
- **Managed route synchronization and dynamic context preservation**: Automatically syncs the managed `cpa-gui` provider `baseUrl` in StepCode's `models.json` with the local prompt proxy, preserves `<project_context>`, `<available_skills>`, `<env>`, and the current working directory when replacing prompts, and skips internal session-title, compaction, and prompt-optimization helper calls.

This is a test build for verifying StepCode system prompt editing; keep using the stable release for daily work.
