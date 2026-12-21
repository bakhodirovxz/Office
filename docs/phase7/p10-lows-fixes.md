# Phase 7 Low findings fixed in Phase 10 WP10 (batches 1 and 2)

Branch `p7-wp10-b12`. Source: `docs/phase10/security/wp10-lows-triage.md`, `docs/phase7/gate-review.md` section 2. L1-L4, L7, L13, L14, L17 are not in these batches.

| # | Status | Fix | Test |
|---|---|---|---|
| L5 | fixed | `Apply::decode_for(bytes, &map)` refuses a paragraph or segment count that differs from the read before it allocates; both callers (`docs-plugins/src/exec.rs`, `plugin-adapter/src/exec.rs`) use it | `plugin-api/tests/api.rs` `apply_decode_for_refuses_counts_before_allocating` |
| L6 | fixed | DNS runs on a helper thread and the wait ends at the whole-fetch deadline; each read re-arms its timeout with the time left (`plugin-host/src/net.rs` `pick`, `once`). Fetch timeouts still do not count toward the switch-off (see L4) | `net::tests::a_resolver_that_hangs_ends_at_the_total_deadline`; the slow-trickle read is not unit-tested (needs a TLS server) |
| L8 | fixed | 192.0.0.0/24, TEST-NET-1/2/3, 198.18.0.0/15; Teredo 2001::/32, 64:ff9b:1::/48, ISATAP, SIIT | `net::tests::address_table` (one address per range, public neighbours pass) |
| L9 | fixed | `web/plugins/host.js` `doFetch` reads the body through a reader and cancels at 1 MiB | reader loop checked in Node on an endless stream (1,048,576 bytes kept); the Playwright spec was not added or run (no shell dist; the page CSP `connect-src 'self'` also blocks a routed foreign origin) |
| L16 | fixed | `lockEdit` added to the Docs `denied_keys` (`plugin-api/src/allow.rs`) | `a_plugin_may_not_clear_a_content_control_edit_lock` |
| L10 | fixed | desktop: no old copy counts as changed, so a first install clears `enabled` and grants left for the id; Android: same rule, and `plugins_enable` refuses an id that `list()` does not hold | `a_first_install_clears_consent_left_for_an_id_that_is_not_installed`; Android: compiled only (see below) |
| L11 | fixed | a different signer counts as changed (desktop: `Package.signer`; Android: the key named in the old `SIGNATURE`, so `install.toml` keeps its format) | `a_new_signer_with_the_same_manifest_resets_consent`; Android: compiled only |
| L12 | fixed | `load_policy` closes on a non-boolean flag, a `trusted_keys` that is not a list of strings, an unknown `[plugins]` key or a top-level key other than `plugins` | `a_policy_that_is_not_understood_is_closed` |
| L15 | fixed | `suite-serve` leaves out an enabled plugin with no `[plugins.sha256]` pin, and says so on stderr | `an_enabled_plugin_without_a_pin_is_left_out` (the other tests now configure a pin) |

Behaviour changes to know: a policy file with a typo now closes the policy (it used to read as "allowed"); an operator of `<product>-serve` must add a pin for every enabled id.

Android has no unit-test harness (the app is built with `packaging/android/build.sh`, no Gradle). `Plugins.java` and `MainActivity.java` compile against android-36 with the Android Studio `javac`. Emulator check not run: install a package, enable it, uninstall it; call `plugins_enable` with an id that is not listed (expect an error row); install the same manifest signed by another key (expect it switched off), as `scripts/mobile/android-plugins.mjs` F6 does for a manifest change.
