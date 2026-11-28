## Summary

<!-- What changes, and why. One feature per pull request. -->

## Spec

<!-- Link the design doc in docs/specs/, or write "none" for a small change. -->

## Swift source ported

<!-- Paths of the Swift files this change ports, at the pinned commit. Write "n/a" if none. -->

-

## Test plan

- [ ] `cargo fmt --all --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] `cargo deny check`

<!-- Say how you tested beyond these, for example against a real relay or with a fixture. -->

## Checklist

- [ ] The test was written first, and it failed before the change.
- [ ] No personal data: no real tailnet IPs, hostnames, usernames, emails, or home paths.
- [ ] No secrets, and no bearer token or terminal rows in logs, `Debug` output, or tests.
- [ ] `docs/porting-map.md` is updated for every Swift file ported.
- [ ] No cmux source code was pasted in.
- [ ] Docs are updated, and unbuilt features are marked as planned.
