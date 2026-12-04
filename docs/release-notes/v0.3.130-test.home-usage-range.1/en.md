## Fixed & Improved

- **Sync Home Overview window with Usage Records**: Switching the time range in Usage Records (`Last 4 Hours`, `Last 24 Hours`, `Today`, `Last 7 Days`, `Last 30 Days`, `All Time`, or `Custom`) now automatically updates the Home Overview query window, success rate, request count, and period label instead of locking Home to the last 24 hours.
- **Persist custom start/end bounds**: Custom range timestamps entered in Usage Records are now persisted in usage view preferences so returning to Home or reopening the app keeps the same window.
- **Live Home usage refresh**: Home Overview now listens for usage record update events with throttled usage-only refreshes to stay in sync with Usage Records without re-fetching credentials or disrupting model health checks.

This is a test build for verifying Home Overview range synchronization; keep using the stable release for daily work.
