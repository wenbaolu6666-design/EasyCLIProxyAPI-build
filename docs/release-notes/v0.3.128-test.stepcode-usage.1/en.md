## Added

- **StepCode in Agent Usage**: Agent Usage now reads StepCode session data (honouring `STEP_CODING_AGENT_SESSION_DIR` and the configured `sessionDir`, falling back to the default sessions directory), counts its token usage, and shows StepCode with the official brand icon in the source list.
- **Session de-duplication**: Repeated entries produced by forked sessions are de-duplicated by StepCode entry ID so usage is not double counted.

This is a test build for verifying the StepCode usage import on top of the latest dev (including the quota page provider tabs); keep using the stable release for daily work.
