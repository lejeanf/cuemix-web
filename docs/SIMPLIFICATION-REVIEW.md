# Simplification review — cuemix-web 0.9.0

Phase 1, read-only audit (2026-12-01, base `ca7484c`). No code was changed. Every finding below
is a proposal; nothing is implemented until the maintainer picks items.

**Legend.** Gain = estimated lines (or crates) removed, net of the replacement code. Risk:
low / med / high. **MD** = needs maintainer decision (touches the wire protocol, OSC addresses,
config keys, the update/install flow, a public route, or removes a contract test).

## Implementation status (phase 2)

The maintainer approved PRs 1–6 (low-risk items). Measured net line changes, CHANGELOG
entries included:

| PR | Branch | Done | Skipped (why) | Net |
|---|---|---|---|---|
| [#69](https://github.com/lejeanf/cuemix-web/pull/69) | `refactor/rust-dead-code-test-helpers` | A7, A8, A11, B4, B5 | B12 (removal lengthens 15 test calls) | −119 |
| [#70](https://github.com/lejeanf/cuemix-web/pull/70) | `refactor/rust-shared-helpers` | A3, A4, A5, A9, A10, B6 (+ first `behind_https` test), B7, B8, B9, B10 | A12 (moved to #71), A13 (no net gain after rustfmt) | −90 |
| [#71](https://github.com/lejeanf/cuemix-web/pull/71) | `refactor/eq-mapping-and-diff` | A1, A2, A12 | EQ arms of `feedback()` (exhaustive match) | −191 |
| [#72](https://github.com/lejeanf/cuemix-web/pull/72) | `refactor/frontend-cleanups` | C1–C6, C8–C10, C14 | C7 (needs an `as Param` cast), C11/C12 (medium risk), C13 (no gain) | −88 |
| [#73](https://github.com/lejeanf/cuemix-web/pull/73) | `refactor/deploy-shared-lib` | D1, D4 | E4 (`bash -n` kept, it is cheap) | −22 |
| this PR | `refactor/ci-and-docs` | E1, E2, E3, E5, E7, E8, E6 (partly) | B2 (rust-embed pin comment): after #63 (sha2/md-5 0.11) the pin itself can go, in its own PR | about −30 |

Total: about −545 lines, below the ≈ 800 estimate. Several items gave less after rustfmt
than the line counts suggested, and the medium-risk ones were left out. The MD items (A6,
B1, B11, D2, D3) are still open.

## Baseline (measured)

| Area | Tracked lines (`wc -l`) |
|---|---|
| `src/` (Rust) | 22,802 (engine 2,653 · motu 4,131 · osc 2,555 · web 3,160 · measure 1,811 · state.rs 2,776 · plug 1,921) |
| `tests/` (incl. 6,019 lines of JSON fixtures) | 9,428 |
| `frontend/src/components` | 6,104 |
| `frontend/src/lib` (incl. tests) | 5,586 |
| `deploy/` | 2,616 |
| `.github/` | 597 |

- Rust runtime dependencies: 21 direct, **124 unique crates** (`cargo tree -e normal`).
- npm: 7 devDependencies, all build-time. The browser gets one JS bundle embedded by rust-embed.

**Overall verdict.** The codebase is not bloated. There are no single-impl traits, no unused
dependencies and no dead routes in the frontend. `PlugTransport` has a real fake in the tests.
The gains are local duplication (JSON file I/O, EQ field mapping, diff emission, test helpers,
shell helpers) plus one real dependency win: tungstenite is built in two versions.

## Total estimate

| Bucket | Lines | Crates |
|---|---|---|
| Low/med risk, no MD (sections A–E) | **≈ 800** (≈ 480 production, ≈ 320 tests/CI/docs/scripts) | 0 |
| MD items (A6, B1, B11, D2, D3) | ≈ +200 | **−13** |
| **All** | **≈ 1,000 (≈ 2 % of 46.5k)** | **124 → 111** |

None of the low-risk items changes the JSON on `/ws` or `/api/v1/*`, the `power` event, OSC
addresses, config keys, `design/vectors/*`, or the security hardening (body validation,
`Command::validate()`, Host allowlist, security headers, minisign, admin token).

---

## Ranked findings

### A. Rust core: engine, state, motu, osc, presets, power, config

| # | Location | Change | Gain | Risk |
|---|---|---|---|---|
| A1 | `src/state.rs:1238-1316` (`EqField`, `eq_parts`); `src/motu/props.rs:477-533` `decode_eq`, `:643-656` `encode_eq_param`; `src/osc/address.rs:109-169` `eq_param`, `:438-447` EQ feedback arms | Make `EqField`/`eq_parts`/`EqField::param` `pub(crate)` and reuse them in props and OSC instead of three hand-written 10-arm mappings. The clamp and 8.24 conversion helpers stay in props. | ≈ 90 | low |
| A2 | `src/state.rs:1616-1836` `MotuState::params_between` (221 lines, 22 `if all \|\|` blocks + 4 hand-built arrays) | Add one local `push(differs, param)` closure/helper. Each field becomes one line. **Emission order must stay identical.** | ≈ 60-80 | low |
| A3 | Four copies of JSON file load/save: `src/osc/settings.rs:302-319`, `src/plug.rs:726-744`, `src/power.rs:321-337`, `src/presets.rs:204-225` (plus `create_dir_all` in `src/web/update.rs:410-413`) | Add `presets::read_json::<T>(path) -> Result<Option<T>>` and `write_json(path, &T, private)`; move `create_dir_all(parent)` into `write_atomic_mode`. Callers keep their post-processing (`sanitized`, labels `retain`). The plug file keeps the private (0600) mode. | ≈ 35 | low |
| A4 | `src/engine.rs:258-338` `EngineHandle` | 11 copies of `.send(..).await.map_err(\|_\| EngineClosed)` and 3 oneshot round-trips → private `send()` and `ask<T>()`. | ≈ 30 | low |
| A5 | `src/engine.rs` emit helpers: `emit(.., ServerEvent::Session(self.session.clone()))` ×6 (l.644, 718, 773, 807, 1037, 1115); sorted insert ×3 (l.640, 788, 900); `preset_hidden` filter ×3 (l.759, 793, 824); "commit an effective param" in `on_command` (l.950-960) and `sequence.rs::write_level` (l.379-389) | `emit_session(origin)`, `insert_sorted`, `unhide`, `commit(origin, param)` helpers. | ≈ 40 | low |
| A6 | `src/state.rs` inline tests `json_contract_shapes` (l.2032), `snapshot_round_trips_through_json` (2063), `native_json_shapes` (2195), `dsp_json_shapes` (2577) | They duplicate `tests/protocol_vectors.rs`, which already serializes every Param/Command/ServerEvent variant (`assert_covers`) against the frozen `design/vectors/protocol.json`. **MD**: they are a second guard on the wire contract (it only matters if someone regenerates the vectors with `UPDATE_VECTORS` and misses the diff). | ≈ 90 (tests) | low · **MD** |
| A7 | Test temp-dir helper copied 6×: `src/engine.rs:1148`, `src/engine/sequence.rs:996`, `src/osc/settings.rs:616`, `src/presets.rs:319`, `src/web/update.rs:607`, `tests/osc_settings.rs:23` (+ `tests/web_server.rs:45`) | One `#[cfg(test)] pub(crate) fn test_dir(prefix, tag)` in src; the integration tests use `tests/support`. | ≈ 30 | none |
| A8 | `tests/osc_settings.rs:23-157` and `tests/osc_bridge.rs:22-81` both define `tmp`, `sock`, `flatten`, `collect`, `send`, `next` | Move them to `tests/support/osc.rs` (support already has `#![allow(dead_code)]`). | ≈ 45 (tests) | none |
| A9 | `src/motu/props.rs:383-425` builds `vec![Frame{..}]` by hand 4× although `frame()` exists; `bool_frame` (l.341-347) | Use `frame()`; `bool_frame` = `frame(id, i, Value::U8(on.into()))`, as `encode_unverified` already does. | ≈ 14 | low |
| A10 | Constants defined twice: `props.rs:108-147` (`GAIN_MAX_DB`, `LINE_GAIN_MAX_DB`, `N_IN_EQ_BANDS`, `N_OUT_EQ`, `N_OUT_EQ_BANDS`, `N_LINE_OUTPUTS`, `TRIM_MAX`) vs `state.rs`; `src/motu/identify.rs:27-28` `P_INPUT_GAIN`/`P_INPUT_PAD` vs props | Derive them from one source (const `as` casts). The main gain is that they can no longer drift. | ≈ 10 | low |
| A11 | Dead or test-only items (grep-verified): `FIXED_8_24_MIN`/`MAX` (`src/motu/protocol.rs:21-24`, definition only); `Pacer::queued_params` (`src/motu/throttle.rs:204`, used only by a test at :306); `Config::from_toml_str` (`src/config.rs:267`, used only in `#[cfg(test)]`); `wait_until` copied in `engine.rs:1128` and `osc/bridge.rs:546`; orphaned doc comment `src/motu/client.rs:309` | Delete them, or mark them `#[cfg(test)]`. | ≈ 20 | none |
| A12 | `src/osc/address.rs:423` `feedback()` always returns `Some` | Return `OscMessage`; callers at `bridge.rs:444, 539, 697` drop the `filter_map`. | ≈ 8 | low |
| A13 | `src/state.rs:903-913` `validate_name(..).map_err(\|e\| format!("{e:#}"))` ×4 | Local closure. Messages stay identical; validation is not weakened. | ≈ 4 | low |

Verification for A:
- `cargo test`, in particular:
  - props: `input_eq_is_active_and_round_trips`, `output_eq_is_active_and_round_trips`, `dsp_index_layouts_match_the_dump`, `table_is_consistent`, `no_panic_on_any_index`, `mapped_params_round_trip`;
  - address: `dsp_addresses_parse`, `every_param_has_feedback_that_parses_back`;
  - state: `diff_replays_to_target`, `all_params_covers_every_addressable_field`, `command_validation_refuses_hostile_strings`;
  - engine: `recall_with_an_identified_device_sends_only_the_difference`, `presets_delete_rename_and_simple_view_flag`, `labels_are_persisted_and_bounded`;
  - settings: `save_and_load_roundtrip_atomically`;
  - `tests/protocol_vectors.rs`, `tests/osc_bridge.rs`, `tests/osc_settings.rs`.
- `cargo clippy -D warnings`, and a grep for `unwrap()`/`expect(` in non-test code.
- Performance: none of these is on the meter or fader hot path except A1/A12 (OSC parse and feedback). Those become a table lookup plus the same match, with no extra allocation.

### B. Rust web, plug, update, measure, and Cargo dependencies

| # | Location | Change | Gain | Risk |
|---|---|---|---|---|
| B1 | `Cargo.toml:28` `tokio-tungstenite = "0.30"` | axum 0.8.9 already pulls tokio-tungstenite/tungstenite **0.29**, so `Cargo.lock` builds both. Going back to 0.29 removes 13 crates: tokio-tungstenite 0.30, tungstenite 0.30, rand/rand_core 0.10, getrandom 0.4, chacha20, sha1 0.11, digest 0.11, block-buffer 0.12, crypto-common 0.2, cpufeatures 0.3, hybrid-array, const-oid. We only use it as a client; per its changelog, 0.30 adds a server-side key check and dependency bumps. **MD**: it reverts a dependabot bump and needs a dependabot ignore until axum moves to 0.30. | **−13 crates** (124 → 111), smaller binary and build | low-med · **MD** |
| B2 | `Cargo.toml:37-39` rust-embed pin comment | The MSRV reason is stale (MSRV is 1.85). The pin is still right for another reason: ≥ 8.8 adds sha2 0.11 (measured +1 crate today, +7 after B1). Rewrite the comment and keep the pin and the dependabot ignore. | 0 | none |
| B3 | Dependency drops | None worth doing. Measured: removing thiserror, futures-util, tower, hyper, hyper-util, getrandom, sha2 and if-addrs together leaves 124 crates, because axum, tungstenite, rust-embed and mdns-sd pull them all anyway, and each has real call sites. Dropping tracing-subscriber features would change log output. | 0 | — |
| B4 | `src/web/update.rs` tests: `http` (l.1130-1155) ≈ `http_ct` (l.1320-1344); server start-up pasted 3× (≈ l.1158, 1230, 1347) | One request helper with optional headers; one `start(cfg, dir)` helper. | ≈ 45 (tests) | none |
| B5 | `src/plug.rs` tests: `serve` (l.936-962) is `serve_seq` (l.1059-1084) with one reply | Fold them into `serve_seq(replies, delay)`. | ≈ 20 (tests) | none |
| B6 | "Rightmost forwarded value" parsing written 4×: `requested_host` (`server.rs:344-358`), `origin_allowed` (`server.rs:557-571`), `client_ip` (`server.rs:504-515`), `admin::behind_https` (`admin.rs:207-218`) | One `last_value(headers, name)`; `origin_allowed` reuses the host selection. **First add a test for `behind_https`**: it has none today. The Host allowlist semantics stay byte-for-byte. | ≈ 15 | low |
| B7 | `src/plug/auth.rs:202-221` `new_cnonce` builds entropy from hashing, clock, counter and pid | `getrandom::fill` (already a dependency, `admin.rs:115`) + the existing `hex()`. Same 32-hex format, stronger randomness; needs an error path (no unwrap). `admin.rs:116` can reuse `hex()`. | ≈ 14 | low |
| B8 | `src/web/update.rs:431-446` (`install`) and `:579-591` (`put_prefs`) | Same four-step guard (origin → `x-cuemix-update` header → admin → size) → `write_guard()`. Same order, same responses. | ≈ 12 | low |
| B9 | `src/web/body.rs:13` `refuse()` duplicated in `update.rs:382-384`; control-character check in `server.rs:638-641` duplicates `body.rs:44-47` | Share `refuse` and `has_forbidden_control()`. Error texts are unchanged. | ≈ 8 | none |
| B10 | `src/web/server.rs:325-335` `host_allowed` and `:371-377` `accepted_hosts` build the extra-host list twice | One `extra_hosts(cfg)` iterator. | ≈ 6 | none |
| B11 | `src/web/server.rs:186-191` route alias `POST /api/update/install` | Never called (grep over `frontend/src`, `deploy`, `tests` finds nothing; `git log -S` on frontend is empty), but documented in `docs/ARCHITECTURE.md:78`. **MD** (public route). | ≈ 5 | low · **MD** |
| B12 | `src/plug.rs:585-588` `http_get` | One-line wrapper over `http_get_auth(url, None, t)`, used only by tests. | ≈ 4 | none |
| B13 | Origin check repeated at the top of 8 handlers (admin ×3, update ×3, api ×2, server ×1) | Optional `route_layer`; needs two layers (`/api/v1` answers JSON, the others text). Only worth it if B6/B8 already touch these handlers. | ≈ 15 | med |

Verification for B:
- `cargo test`, in particular:
  - `tests/web_server.rs`: `update_endpoints_refuse_cross_site_origins`, `admin_token_pairing_and_enforcement`, `websocket_frames_are_checked_before_dispatch`, `host_names_an_outside_attacker_could_own_are_refused`, `requests_for_an_unknown_host_name_are_refused_everywhere`;
  - `tests/motu_client.rs` and `tests/mock_motu.rs` for B1;
  - update.rs: `routes_enforce_the_header_and_the_body_limit`, `hostile_bodies_are_refused_before_anything_is_written`;
  - plug: `a_shelly_digest_challenge_is_answered_once`, `auth_failures_are_explained`;
  - server: `origin_rules`, `client_ip_prefers_forwarded_only_when_trusted`.
- For B1: `cargo tree -e normal | sort -u | wc -l`, the musl release size before and after, `cargo audit`, and one hardware session (MOTU client).

Checked and left alone in B: the one hand-written HTTP client (`plug.rs`) is the only one, since `update.rs` does no HTTP and `mpd.rs` speaks MPD. `valid_tag`/`parse_version` and `host_part`/`parse_origin` stay separate on purpose: merging them would accept a leading `+` and loosen validation. The size check in `api.rs` `parse_command` stays because removing it changes status codes.

### C. Frontend (`frontend/src`)

svelte-check reports 0 warnings, so there are no unused scoped selectors. Every `app.css` token is used (`--meter-*` are read from `lib/meters.ts:151-153`). `@tsconfig/svelte` is used (`tsconfig.json:2`); dropping it means copying 5 options, which is not worth it.

| # | Location | Change | Gain | Risk |
|---|---|---|---|---|
| C1 | `lib/strings.ts`: unused `eqBypass` (30), `hpf` (41), `advanced.close` (117), `plug.title` (121), `plug.warmingUp` (143), `osc.title` (175), `version.title` (235); `plug.save/saving/saved/cancel/close/noServer` (154-159) repeat `S.dialog.*` | Delete the unused strings; point `SpeakerPlug.svelte:196-202` at `S.dialog.*` (as OscPanel does). | ≈ 13 | low |
| C2 | Dead exports (grep: definition only): `fader.ts:48` `dbToGain`, `meterMap.ts:60` `PREAMPS`. Test-only: `eq.ts:15-19` `bwToQ` (obsolete: `bw_oct` now holds Q), `validate.ts:11` `isHexColor`. `protocol.ts:337, 361-363` mirror Rust constants that only doc comments use | Delete the first four with their test lines; keep or delete the protocol mirrors (maintainer taste). | ≈ 12 | low |
| C3 | `components/Remote.svelte:152-207`: Monitor and Phones cards are copies | One `{#snippet card(...)}`, refs held in a record. Same DOM. | ≈ 25 | low-med |
| C4 | `components/Output.svelte:56-100`: two Knob + Meter blocks; `dbText` + volume-knob curve defined in both `Output.svelte:16-18` and `Remote.svelte:20-22` | One snippet; export `VOL_CURVE`/`dbText` from `lib/fader.ts`. | ≈ 20 | low |
| C5 | `components/Knob.svelte:151-175`: wheel and key handlers repeat the step logic | `nudge(dir, fine)`. | ≈ 8 | low |
| C6 | `label.sw` CSS identical in `SpeakerPlug.svelte:207-218` and `VersionPanel.svelte:120-131` | Move it into Dialog.svelte's shared `:global` block. | ≈ 11 | low |
| C7 | `lib/store.svelte.ts:545-568` `setEq`: input and output branches differ only by prefix | Template the param name. The wire JSON is unchanged. | ≈ 5 | low |
| C8 | Page-relative base path computed 3×: `store.svelte.ts:30, 36`, `update.ts:57` | One `pageBase(loc)`. | ≈ 5 | low |
| C9 | `UpdateBadge.svelte:32-35` `when` = `VersionPanel.svelte:46-49` `dateTime` | Move to `lib/update.ts`. | ≈ 5 | low |
| C10 | `TopBar.svelte:13` `moreBtn` is bound but never read; the `li` rule is split (l.358/368) | Delete it / merge the rule. | ≈ 4 | low |
| C11 | `OscPanel` and `SpeakerPlug` share the save/timeout/error state machine (errSeq, saving/justSaved, 8 s timeout effect, `close()`; `close()` also appears in VersionPanel and AdvancedDialog) | Small rune helper class + `store.closeAdvanced()`. Effect ordering is subtle. | ≈ 15-20 | med |
| C12 | Active-toggle CSS (`.on`, `.red/.amber`, `:disabled`) repeated in `Strip`, `Preamps`, `ControlRoom`, `DspPanel` (Output's differs on purpose) | One global rule; needs `:is()`/specificity care against the scoped backgrounds. | ≈ 30 | med |
| C13 | Tests: `misc.test.ts:64-76` is a subset of `:305-319`; hwmap tests split between `hwmap.test.ts` and `misc.test.ts:159-178` | Merge them and drop only the duplicate asserts. | ≈ 8 (tests) | low |
| C14 | `RoomTest.svelte` ≈ l.177-180: idempotent `cleanup()` called in both `catch` and `finally` | Drop the call in `catch`. | ≈ 3 | low |

Verification for C:
- `npm run check` (svelte-check), `npm test` (vitest: `fader`, `power`, `reducer`, `roomEq`, `osc`, `plug`, `store.version`, `misc`, `hwmap`), `npm run build`, then `cargo build` so the bundle is embedded.
- Visual check against the demo server: Simple view (C3), Output tab (C4), plug and version tabs (C6), the toggles in their on/off/disabled states (C12), and OSC/plug save, error and timeout (C11).

Skipped on purpose:
- Fader vs Knob drag code: they already share `gesture.ts`, and the rest differs by design.
- Dialog vs AdvancedDialog: no duplication.
- Tiny lib modules: each exists to be unit-tested.
- Generating TS types from Rust (e.g. ts-rs, ≈ −150 lines): **MD**. It touches the build and the iOS contract, and the vectors test already catches drift.

### D. Deploy scripts

There is no curl|bash install path. `linux-setup.sh` and `proxmox-setup.sh` already need a checkout (they die without the templates; README says so). Two pieces must stay self-contained: `cuemix-update.sh`, which is copied alone to `/usr/local/sbin`, and the in-container provision heredoc.

| # | Location | Change | Gain | Risk |
|---|---|---|---|---|
| D1 | Colours, `log_*`, `die`, `run`, `cleanup`+trap: `linux-setup.sh:53-88` ≡ `proxmox-setup.sh:44-80` (identical except for one blank line; verified with `diff`); `install_if_changed` (linux 399-409, proxmox 407-417); update-unit list (linux l.34 vs proxmox l.768); repeated "missing X (run from a checkout)" checks | `deploy/lib/common.sh`, sourced by both setup scripts. Add `deploy/lib/*.sh` to the shellcheck/`bash -n` globs in `ci.yml:103-105`. | ≈ 45 | low |
| D2 | `proxmox-setup.sh:635-746` provision heredoc re-implements download + minisign + sha256 (700-727), user creation (662-666) and the source-build fallback (668-698); `cuemix-update` is pushed into the container just before (l.757) | Give `cuemix-update` a first-install mode and call it from the heredoc. This also routes first installs through the updater's stricter path (unprivileged minisign, only the binary extracted). It would also close a gap: the fallback at l.701 swallows **any** API error, so a GitHub rate limit silently builds unsigned `main`, whereas HANDOFF §6.1 only asks for the fallback "si aucune release n'existe encore". **MD** (install flow). | ≈ 60 | med · **MD** |
| D3 | `linux-setup.sh:298-346` `download_release`/`install_binary` and `detect_target` (221-239) duplicate `cuemix-update.sh:523-605` | Same first-install mode. Differences to decide: linux prefers the `.deb` when dpkg exists, and supports `INSTALL_DIR`. Do **not** `source` cuemix-update.sh (names collide). **MD**. | ≈ 45 | med · **MD** |
| D4 | Stale comments: `cuemix-update.sh:934` ("the tests call the functions above": none do); `linux-setup.sh:33` "Daily" (the timer is hourly); `linux-setup.sh:349` "manual only" (web-requested installs exist); the dry-run plan at `cuemix-update.sh:878-879` omits the minisign step | Fix the text. | 0 | none |

No dead shell functions or variables: every name was grep-counted.

Verification for D: `bash -n` and `shellcheck -x`; diff the `--help`, `linux-setup.sh --dry-run` and `--uninstall --dry-run` output before and after. D2/D3 need a real Proxmox install and a Raspberry Pi/Debian install test.

### E. CI, docs, vectors

| # | Location | Change | Gain | Risk |
|---|---|---|---|---|
| E1 | `.github/workflows/ci.yml:51-73` (`rust`) + `:75-93` (`msrv`) | One matrix job. **Job names must stay exactly "Rust (fmt, clippy, test)" and "MSRV (1.85)"**, because branch protection uses them. | ≈ 14 | med |
| E2 | `release.yml:206-211` sparse-checks-out `deploy/min-version` only to upload it; `sign` already copies it (l.180) | Publish the copy from the signatures artifact. It is the same file, and the published copy becomes the exact one that was signed. | ≈ 5 | low |
| E3 | `release.yml:117, 131-136, 247-260`: Docker downloads separate raw-binary artifacts | Extract `cuemix-web` from the release tarballs instead (same bytes). Test it on a pre-release tag. | ≈ 6 | low-med |
| E4 | `ci.yml:102-103` `bash -n` loop | Redundant with shellcheck (it fails on SC1xxx parse errors). Optional. | 2 | low |
| E5 | OSC table in README 188-233 vs ARCHITECTURE §3.6 409-430: **already drifted** (README lacks `/mix/main/power` and `/controlroom/phones/power`; the "not sent over OSC" lists differ; `/sync` is missing from ARCHITECTURE's table) | Keep the English README table as the single table; ARCHITECTURE keeps the bridge internals plus a link. HANDOFF §3.1 is untouched. | ≈ 20 | low |
| E6 | ARCHITECTURE §5 (519-543) restates the workflow YAML line by line | Keep the rationale, link the files. | ≈ 12 | low |
| E7 | **Stale statements**: ARCHITECTURE:601 says password-protected plugs are not supported, but Digest/Basic auth shipped in 0.9.0; ARCHITECTURE:602 says "Pas d'authentification", but the admin token exists (D33); README 281/326 mention only sha256, not the `.minisig` signature; ARCHITECTURE 497-499 duplicates README 310-311 | Correct and link. This is a correctness fix more than a size gain. | ≈ 3 | none |
| E8 | README "Make targets" table (73-85) duplicates `make help` | Optional, maintainer taste. | ≈ 10 | low |

Kept as is:
- security.yml has no overlap with ci.yml.
- gitleaks and the RFC1918 grep overlap only partly (history vs HEAD, and HANDOFF.md is allowlisted in one only).
- The release frontend build is deliberately uncached.
- The systemd hardening lines shared by two units: a drop-in would add an installed file, so it is not worth it.
- All three `design/vectors/*.json` files are used: `protocol.json` by Rust and TS tests, `speaker-plug-urls.json` by `plug.rs`/`plug.ts`, `volume-knob.json` by `fader.ts`.

---

## Proposed PR split (after approval; one theme per PR)

| PR | Items | Expected gain |
|---|---|---|
| 1. Rust dead code + test helpers | A7, A8, A11, B4, B5, B12 | ≈ 165 lines, zero risk |
| 2. Rust shared helpers | A3, A4, A5, A9, A10, A12, A13, B6 (with the new `behind_https` test), B7, B8, B9, B10 | ≈ 210 lines |
| 3. EQ mapping + diff emission | A1, A2 | ≈ 160 lines |
| 4. Frontend cleanups | C1-C10, C13, C14 (+ C11/C12 if wanted) | ≈ 120-165 lines |
| 5. Deploy shared lib + stale comments | D1, D4, E4 | ≈ 50 lines |
| 6. CI + docs | E1, E2, E3, E5-E8, B2 | ≈ 70 lines |
| MD, separately if approved | B1 (tungstenite 0.29), B11 (alias route), A6 (inline JSON tests), D2/D3 (installer through `cuemix-update`) | ≈ 200 lines, −13 crates |

Each PR must pass `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, and frontend `svelte-check`, `vitest` and `build`, and must update `ARCHITECTURE.md`/`README.md`/`CHANGELOG.md` where the change is visible there.
