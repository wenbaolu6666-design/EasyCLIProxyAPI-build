## Added

- **StepCode desktop client support**: The local clients page adds a StepCode card with the official brand mark. It detects the installation and writes a managed "CLIProxyAPI" provider pointing at the local gateway into StepCode's config.toml and models.json, with enable, app restart and restore-original-configuration flows.
- **Gateway keys are written as literals**: `$` and a leading `!` in the key are escaped so StepCode's config parser does not expand them, keeping authentication working.

This is a test build for verifying the StepCode client integration on top of the latest dev (including the quota page provider tabs); keep using the stable release for daily work.
