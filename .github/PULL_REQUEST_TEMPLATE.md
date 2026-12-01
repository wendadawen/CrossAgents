## Summary

<!-- Describe what this PR changes and why. -->

## Related Issue

<!-- Fixes #... (if applicable) -->

## Type of Change

- [ ] Bug fix
- [ ] New feature
- [ ] Refactor / cleanup
- [ ] Documentation / CI / tooling

## Checklist

- [ ] `cargo check --workspace --tests --locked` passes
- [ ] If `crates/api-types` or `crates/core` (`ts` feature) changed, regenerated `bindings/` with `cargo test -p crossagents-api-types --lib --locked`
- [ ] `npm --prefix apps/gui run typecheck` and `npm --prefix apps/gui test` pass
- [ ] If GUI metrics decreased, updated `apps/gui/scripts/ui-metrics.json` in this PR
- [ ] No version bumps in `Cargo.toml` / `package.json` (unless this is an explicit release PR)
- [ ] No personal paths, private URLs, API keys, or credentials included
