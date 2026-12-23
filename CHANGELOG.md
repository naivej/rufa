# Changelog

## 0.1.2

### Improvements

- Reduce startup time and memory use by reading verified game database blocks on demand.
- Reuse compatible calculations across pilots, fit comparisons and graph samples.
- Reuse fitted ships across fighter attacks and range graphs. Evaluate independent fleet swaps in parallel and return results in the requested order.
- Speed up searches for saved fits with specific modules on profiles without a module index.

### Fixes

- Measure saved fit titles and notes in UTF-8 bytes across browser views and desktop refreshes. This keeps valid titles visible on UTF-16 profiles and consistently rejects text over the limit.

### Packaging

- Ship smaller native binaries with prebuilt tool definitions.
- Compress the offline source download as `.tar.xz`. Platform downloads keep their existing filenames.
- Move the Chinese Kestrel example to the test fixtures and omit it from binary downloads.

## 0.1.1

### Features

- Import EFT and skill text with any mix of English, French, Japanese, Korean, Russian and Simplified Chinese. Use `game_data_language` per lookup or export, including MultiBuy. English is the default. MCP and skill instructions stay in English.

### Improvements

- Update Refine to precompute skill modifiers and use its fitted item counts for racks with empty slots.

## 0.1.0

First release
