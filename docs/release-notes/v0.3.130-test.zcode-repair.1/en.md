## Fixed

- **ZCode repair no longer stays stuck in needs-repair**: When applying or repairing ZCode configuration with a default model that was previously unchecked in `personalModelIds`, EasyCLIProxyAPI now includes only that selected default model in `personalModelIds` (and `modelOrder`) while keeping other hidden models hidden and preserving custom order.
- **Keep ZCode configured when disabling the active model in the catalog editor**: Unchecking the current default model in ZCode Model Catalog Settings now moves `defaultModelSelection` to the first remaining enabled model.

This is a test build for verifying the ZCode repair fix; keep using the stable release for daily work.
