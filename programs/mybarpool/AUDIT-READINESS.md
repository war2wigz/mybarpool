# Audit readiness

The entry point for an outside reviewer of the MyBarPool program. It is written for someone
who has read nothing else in this repository; the specification it refers to is
[`docs/PROGRAM.md`](../../docs/PROGRAM.md) (the mechanical spec: accounts, instructions,
algorithms, errors, invariants) and [`docs/ARCHITECTURE.md`](../../docs/ARCHITECTURE.md)
(the why). Section references like §4.3 are to PROGRAM.md unless marked otherwise.

The program was reviewed by the internal security audit of 2026-10-23
([`docs/audits/2026-10-23-internal-audit.md`](../../docs/audits/2026-10-23-internal-audit.md)):
four independent reviewers, one slice each, reporting in the fixed audit format. Its
findings are fixed and tested, and the program is **frozen** at this commit for the first
mainnet deployment: no instruction, account, event or error changes without a CHANGELOG
entry and a new review of the change. This document was refreshed for that audit's fixes;
the numbers below are from the commit the report names.

## 1. Scope and build

**Crate:** `programs/mybarpool` (Anchor 1.2.0, `crate-type = ["cdylib", "lib"]`).
**Program id:** `declare_id!("5SrgR4uZH2xqvNvJVgLddFuLMLaiYbbsXtmtS4rvLfD6")` is the
mainnet id (set 2026-10-23; the placeholder before it was `3jk4YM9xnpoMYK3nuaUHZ59SCDxwExfT9EHxwP2wRMBw`).
CI syncs the id to a fresh keypair on every run (`anchor keys sync`), and the committed IDL is
compared to the build with the id normalised. The id and the config PDA are in the README.

**Build:** `anchor build --arch v3`. The ELF must be SBPFv3 (`readelf -h
target/deploy/mybarpool.so` shows `Flags: 0x3`; CI fails otherwise). The verifiable build
(`.github/workflows/verifiable-build.yml`) runs `solana-verify build --arch v3` (0.5.2) in the
Solana Foundation's image pinned by digest and compares the hash with the plain build.

**Suites** (all run in CI on every push; `.github/workflows/ci.yml`, `lints.yml`):

| Suite | Command | What it covers |
|---|---|---|
| Mollusk unit tests | `cargo test -p mybarpool --locked` | 372 tests over every instruction in isolation and in chains, with the `Clock` and `SlotHashes` sysvars set directly; the Entropy fork's verified bytecode loaded as a second program; the shared vector files cross-checked against the SDK |
| Compute-unit table | `cargo bench -p mybarpool --locked` | Measures 56 rows directly with Mollusk. A failed instruction stops the run; new or changed measurements prepend a table to `compute_units.md` for review. |
| Localnet | `anchor test` (Surfpool 1.7.0 forking mainnet) | 17 files, 130 tests: the per-step suites and eight lifecycle scripts under `tests/lifecycle/`, one per path from creation to `close_pool`, against the real SKR and ORE mints |
| Fuzzer | `fuzz/` — see its [README](../../fuzz/README.md) | Mollusk fixtures ejected from every unit-test instruction (904), replayed and mutated under proptest for a fixed budget, checked against the §10 Money oracle; CI runs the harness's own tests, then 600 s. At this commit: 2,954,050 cases in 600 s (seed 10672233035546288790), clean. On the 2026-10-23 bytecode: 2,820,630 in 600 s (seed 2114127522115581660) and 4,271,419 in 900 s (seed 9023521409103873441), both clean |
| Schema snapshot | `cargo test -p mybarpool --test schema` | `tests/fixtures/schema-snapshot.json` against the committed IDL: additive changes only (§10 Layout) |
| Lints | `DYLINT_RUSTFLAGS="-D warnings" cargo dylint --all --workspace -- --lib` | OtterSec anchor-lints at a pinned commit; see §5 |
| Dependency audit | `cargo audit --deny warnings` | RustSec against `Cargo.lock`, with the ignores in `.cargo/audit.toml`; see §6 |
| SDK | `npm ci && npm test` in `packages/shared` | The reference algorithms (§6) with 100 % branch coverage on the money and winner functions |

**Pinned toolchain** (ARCHITECTURE › Toolchain; bumps are their own commit with the suite
green before and after):

| Tool | Version |
|---|---|
| Agave / Solana CLI | 4.3.2 (program bytes identical to the 4.3.0 build; both run platform-tools v1.57) |
| Anchor | 1.2.0 |
| platform-tools | v1.57 (SBF rustc 1.95) |
| Host rustc | `rust-toolchain.toml`; crate `rust-version` 1.89 |
| Mollusk | 0.16.2 |
| Surfpool | 1.7.0 |
| `solana-verify` | 0.5.2 |
| cargo-dylint / anchor-lints | 6.1.0 / `otter-sec/anchor-lints@d8116dd`, nightly-2025-09-18 |
| cargo-audit | 0.22.2 |
| `@solana/kit` / Node | 8.4.0 / 22 |
| Entropy fork | `war2wigz/entropy@5a869c8` (fixture `tests/fixtures/entropy-5a869c8.so`, rebuilt and compared in CI) |

## 2. What the program does

A pool is a 5 × 5 grid of 25 boxes on one NFL game. Players buy boxes at a fixed price; the
program assigns positions from the SlotHashes sysvar (§6.1). When the 25th box sells the
pool locks; the digits 0–9 are then shuffled onto both axes from a value sampled on the
platform's own Entropy deployment (commit-reveal randomness with a slot-hash component,
§4.4, §6.2) — bound to the pool before the sample, verified against the commit at the draw
(`var_commit`). As each quarter's score is posted the program pays that quarter's winner
(§4.5, §6.3): the box at the row and column of the two scores' last digits. Fees — platform
5 %, creator 5 % plus an optional add-on, an optional integrator share, 15 % in total at most,
all fixed on the pool at creation — move with the first non-zero prize. Sponsors may add to
the prizes before kickoff; a sponsorship is returned if the pool never plays. A pool that does
not fill, or whose game is postponed, cancelled or suspended, is returned (or, after a payout,
split evenly) by the keeper; a pool nobody resolves can be reclaimed by its owners thirty days
after the scheduled kickoff. Every account closes once it holds nothing: rent goes to the
platform's fee wallet, or to the creator when the pool was abandoned.

**Who may do what** (ARCHITECTURE › Trust model):

| Key | Can do | Held in |
|---|---|---|
| Admin | `update_config` within hard-coded ceilings (`platform_bps ≤ 500`, `creator_bps ≤ 500`, add-on budget ≤ 500, total ≤ 1500); pause inflows; per-wallet limit overrides; `mark_game`; `cancel_pool`; `replace_var` on a `Var` whose window is gone from `SlotHashes` (never one with a sample; at most two per pool) | Squads multisig |
| Score authority (keeper) | `create_game`, `update_kickoff` (within 72 hours each side of the scheduled kickoff), `post_scores`, `settle`; `set_var`, `draw` (applies the value the commit and the slot hash fix; it chooses nothing); `return_boxes`, `return_sponsorship`, `split` | Cloud KMS |
| Upgrade authority | Deploy new versions; `initialize` (it becomes the first admin) | Squads multisig |
| Anyone | `buy`, `create_pool`, `sponsor`, `rotate_gate_key` (own pools), `sample_var`, `reclaim` / `reclaim_sponsorship` (own boxes / sponsorship), `close_pool`, `close_sponsorship`, `close_counter` | Their wallets |

**What the keeper cannot do.** It supplies no destination the program does not verify: the
winner is recomputed from the stored axes and scores (`WinnerMismatch`), fee destinations
are `config.fee_wallet`, `pool.creator`, `pool.integrator` by `address` constraint, returns
go to the owners recorded on the pool and the wallet recorded on each `Sponsorship`. It cannot
settle out of order, without a draw, before a score is posted, or twice; cannot replace a `Var`
at all (admin only, and only once the window is gone), nor re-point the bound one at a later end
slot by closing and re-opening it (`VarEndAtMismatch`); cannot draw once a quarter is posted
(`DrawAfterScores`); cannot touch `config`. **What a pause does:** blocks `create_pool`, `buy`,
`sponsor` — the three inflows — and nothing else; every outflow (settle, return, split,
reclaim, close) runs while paused, so a pause can never trap funds.

## 3. Invariants and their tests

PROGRAM §10, bullet by bullet. Mollusk tests are `programs/mybarpool/tests/<file>.rs ::
<name>`; localnet items are `tests/<file>.test.ts` by item number; lifecycle scripts are
`tests/lifecycle/NN-*.test.ts`; fuzz lines are `fuzz/src/oracle.rs`.

**Money** — vault balance = §3.4 at every point; total out = total in; funds only move to a
box owner, a sponsor's recorded wallet, `fee_wallet`, `creator`, `integrator`.
- Mollusk: `settle::settle_q3_and_q4_in_turn_settle_the_pool_and_money_in_equals_money_out`,
  `settle::the_fee_transfers_are_atomic_with_the_prize`,
  `settle::settle_with_wrong_fee_wallet_creator_game_or_config`,
  `settle::close_pool_with_the_wrong_fee_wallet_or_creator_is_fee_account_mismatch`,
  `returns::return_boxes_is_atomic_when_the_vault_is_short`,
  `returns::return_sponsorship_pays_the_wallet_and_closes_the_account`, every `close.rs` chain
  (`assert_invariant` after each step, `total_out` at the end).
- Localnet: every lifecycle script calls `expectVaultInvariant` after each phase and asserts
  in = out at `close_pool` (01, 02, 05, 06 explicitly).
- Fuzz: O3 (conservation and destinations), O4 (§3.4 for every pool whose input satisfied it),
  O2 (a failure moves nothing).

**Ordering** — quarters settle in order; scores post in order and never decrease; no
settlement without a draw; no draw without a sampled, revealed `Var` whose seed hashes to the
recorded commit, carrying the end slot the pool recorded; no `Var` replaced once sampled, nor
while its window is still in `SlotHashes`; no draw once a quarter is posted.
- Mollusk: `settle::settle_out_of_order_is_quarter_out_of_order`,
  `games::post_scores_out_of_order_is_quarter_out_of_order`,
  `games::post_scores_lower_than_the_previous_post_is_score_decreased`,
  `settle::settle_needs_a_drawn_pool`,
  `settle::settle_a_quarter_whose_score_is_not_posted_is_scores_not_posted`,
  `draw::draw_refuses_an_unrevealed_or_inconsistent_value`,
  `draw::draw_binding_errors_not_sampled_here_mismatch_not_set`,
  `draw::draw_refuses_a_var_whose_commit_field_matches_but_whose_seed_does_not_hash_to_it`,
  `draw::draw_refuses_a_self_consistent_var_whose_seed_matches_a_different_commit`,
  `draw::replace_var_on_a_sampled_pool_is_var_already_sampled`,
  `draw::sample_var_binding_errors_var_not_set_var_mismatch_var_already_sampled`,
  `draw::keeper_cannot_rebind_by_closing_and_reopening_the_var`,
  `draw::draw_refuses_a_var_whose_end_slot_is_not_the_recorded_one`,
  `draw::set_var_refuses_an_end_slot_more_than_the_lead_ahead`,
  `draw::replace_var_only_after_the_window_is_gone`,
  `draw::draw_after_the_first_score_post_is_refused` (2026-10-23 audit).
- Localnet: `settlement.test.ts` items 1, 4, 6; `draw.test.ts` (including `SampleWindowOpen`
  and the lead bound); lifecycle 01–02, 05–07 (the full order), 04 and 08 (no settlement
  without the game / the draw).

**Timing** — no `buy`/`sponsor` at or after `recorded_kickoff`; no unfilled `return_boxes`
before it; no `update_kickoff` once passed; no `reclaim` before `scheduled_kickoff + 30 d`
regardless of `update_kickoff`.
- Mollusk: `buy::buy_after_kickoff_on_a_marked_game_or_while_paused_is_refused`,
  `sponsor::sponsor_is_allowed_on_open_locked_and_drawn_and_refused_on_terminal_pools`,
  `returns::return_boxes_unfilled_before_kickoff_is_not_returnable`,
  `returns::return_boxes_unfilled_reads_the_recorded_kickoff`,
  `games::update_kickoff_later_moves_recorded_only_and_emits_kickoff_updated` (and its
  too-late case), `reclaim::reclaim_is_measured_from_the_scheduled_kickoff`,
  `reclaim::reclaim_sponsorship_too_early_or_after_fees`.
- Localnet: `pools.test.ts` item 7; `unresolved.test.ts` items 1–2; lifecycle 03 (SalesClosed
  past kickoff, NotReturnable before), 08 (ReclaimTooEarly, then the window).
- Fuzz: the `clock` mutation (±60 days) under O2–O4.

**Authority** — admin and keeper instructions refuse each other's key; `replace_var`,
`mark_game`, `cancel_pool` admin-only; the keeper never supplies an unverified destination.
- Mollusk: `games::create_game_by_the_admin_or_a_stranger_is_unauthorized`,
  `settle::settle_by_the_admin_or_a_stranger_is_unauthorized`,
  `returns::return_boxes_by_anyone_but_the_keeper_is_unauthorized`,
  `returns::return_sponsorship_by_the_admin_is_unauthorized`,
  `returns::cancel_pool_by_anyone_but_the_admin_is_unauthorized`,
  `split::split_by_the_admin_is_unauthorized`,
  `draw::replace_var_by_the_admin_on_an_unsampled_pool_rebinds_and_counts` (and the keeper
  refused), `config::set_wallet_override_creates_then_updates_in_place_and_rejects_the_keeper`,
  `settle::settle_with_the_wrong_winner_is_winner_mismatch`,
  `settle::integrator_variant_without_or_with_the_wrong_integrator_is_fee_account_mismatch`.
- Localnet: `games.test.ts`, `config.test.ts` (wrong signer per instruction);
  `pools.test.ts` item 9 (a stranger's `rotate_gate_key`).
- Fuzz: the `signer` and `alias` mutations under O2 (a refusal moves nothing) and O3.

**Limits** — price ladder, presets, add-on budget, open-pool and own-box caps with override
precedence, sponsorship minimum and cap.
- Mollusk: `pools::price_must_be_on_the_ladder`, `config::default_preset_outside_the_three_is_invalid_preset`,
  `pools::addon_budget_is_the_configs_not_the_constant`,
  `pools::open_pool_limit_with_override_precedence`,
  `pools::initial_boxes_is_capped_by_max_own_boxes_with_override_precedence`,
  `buy::the_creator_is_capped_at_max_own_boxes_with_override_precedence`,
  `sponsor::below_one_box_price_is_sponsorship_too_small`,
  `sponsor::the_per_token_cap_is_exact_and_read_from_the_config_now`,
  `config::invariant_*` (the four config invariants), `config::set_wallet_override_rejects_zero_and_above_absolute_limits`.
- Localnet: `pools.test.ts` items 2, 3, 4, 6.
- Fuzz: O5 (`creator_boxes ≤ max_own_boxes` with override precedence on every successful
  `buy`).

**Fees** — independent of `sponsored_total`; paid exactly once; never on a returned pool;
`FinalOnly` pays them with the final.
- Mollusk: `settle::settle_q2_pays_the_prize_only_fees_once`,
  `settle::settle_moves_the_stored_fees_not_a_recomputation_from_the_config`,
  `settle::final_only_q1_to_q3_record_the_box_and_move_nothing`,
  `settle::final_only_q4_pays_everything_and_the_fees_now`,
  `returns::return_boxes_final_only_after_three_empty_settlements_returns_the_price`,
  `returns::cancel_pool_on_a_terminal_pool_is_not_returnable` and the `FeesAlreadyPaid`
  cases in `returns.rs` / `reclaim.rs`.
- Localnet: `settlement.test.ts` items 1–3, 6; lifecycle 01 (fees at Q1 only), 02 (fees
  unaffected by two sponsorships), 05 (`return_sponsorship` → `FeesAlreadyPaid`), 07
  (FinalOnly: nothing through Q3, everything at Q4).

**Rent** — every closable account closes to its destination; nothing un-closable in any
terminal state.
- Mollusk: `settle::close_pool_sol_sends_both_rents_to_the_fee_wallet`,
  `settle::close_pool_abandoned_goes_to_the_creator`,
  `settle::close_pool_ore_sweeps_the_dust_creates_the_ata_and_closes_the_vault`,
  `settle::close_pool_skr_token_2022_closes_the_vault`,
  `settle::close_pool_needs_a_terminal_pool_without_open_sponsorships_or_outstanding_boxes`,
  `close::chain_*` (one per terminal path, every account closed),
  `close::close_counter_once_a_return_took_the_last_open_pool_to_zero`,
  `sponsor::close_counter_at_zero_sends_rent_to_fee_wallet_without_a_signer`,
  `config::close_wallet_override_returns_rent_to_admin_and_emits_the_closed_values`.
- Localnet: `settlement.test.ts` item 7, `returns.test.ts` item 5, `unresolved.test.ts`;
  every lifecycle script ends in `close_pool` with the destination and both rents asserted
  (01 also `close_counter`; 02 and 05 `close_sponsorship`; 08 to the creator).

**Layout** — a snapshot test freezes account offsets and event schemas after Step 8; changes
additive only.
- `tests/schema.rs` (five tests, three of them negatives naming the item) against
  `tests/fixtures/schema-snapshot.json`; `tests/layout.rs` pins every byte offset and size;
  `tests/errors.rs` the 65 codes.

**Composability** — no instruction reads the instructions sysvar or depends on its
neighbours.
- Mollusk: `buy::buy_and_sponsor_are_unaffected_by_neighbouring_instructions`,
  `buy::buy_gated_is_composable`, `settle::settle_is_unaffected_by_neighbouring_instructions`,
  `returns::return_boxes_composes_with_neighbours`, `reclaim::reclaim_composes_with_neighbours`,
  `games::post_scores_and_update_kickoff_are_unaffected_by_neighbouring_instructions`,
  `config::update_config_and_set_override_are_unaffected_by_neighbouring_instructions`,
  `draw::set_var_sample_var_and_draw_are_unaffected_by_neighbouring_instructions`.
- Localnet: `pools.test.ts` item 14 (a memo before, a compute-budget instruction after, on a
  gated buy); every `sample_var`, `settle` and return transaction carries a compute-budget
  instruction in front.

**Account types** — seed-only and destination wallets are `UncheckedAccount` with an
`address` / `has_one` constraint, never `SystemAccount`; every CPI target is a fixed address;
every account read after a CPI is reloaded.
- §4 below lists every `UncheckedAccount`; `draw::the_reload_test_sampled_hash_is_the_sysvar_entry_though_the_var_was_zero_before_the_cpi`
  covers the one post-CPI read (`sample_var` reloads the `Var`); the lints
  `overconstrained_seed_account`, `arbitrary_cpi_call`, `missing_account_reload` run in CI
  (§5).

## 4. Account constraints

**PDA seeds** (`src/constants.rs`; bumps stored on the account and re-derived with `bump =`):

| Account | Seeds |
|---|---|
| `PlatformConfig` | `["config"]` |
| `WalletOverride` | `["override", wallet]` |
| `GameRecord` | `["game", season (u16 LE), week, home, away, scheduled_kickoff (i64 LE)]` |
| `Pool` | `["pool", game, creator, nonce (u64 LE)]` |
| vault | `["vault", pool]` (a system account for SOL, a token account for SPL; signer seeds for every outbound transfer) |
| `CreatorCounter` | `["counter", creator, game]` |
| `Sponsorship` | `["sponsorship", pool, sponsor wallet]` |
| event authority | Anchor's `["__event_authority"]` (the `emit_cpi!` pair on every emitting instruction) |

**Every `UncheckedAccount`** (47, the seven `memo_program` slots in one row; the `CHECK` line is the one Anchor requires, the constraint
column is the `#[account]` attribute; "checked in the handler" names the `require!` that
pins it):

| File | Field | CHECK | Constraint |
|---|---|---|---|
| `buy.rs` | `vault` | seeds + the stored `vault_bump` pin it to `pool.vault`. | `mut, seeds = [VAULT_SEED, pool.key().as_ref()], bump = pool.vault_bump` |
| `buy.rs` | `wallet_override` | seeds pin it to the canonical address; decoded only when it holds this program's data. | `seeds = [OVERRIDE_SEED, pool.creator.as_ref()], bump` |
| `buy.rs` | `slot_hashes` | `address = sysvar::slot_hashes::ID`. | `address = sysvar::slot_hashes::ID` |
| `buy.rs` | `gate_key?` | read for its key and `is_signer` only, inside the handler, against `pool.gate_key`; never written, never a CPI target. | `(none; checked in the handler)` |
| `close_counter.rs` | `fee_wallet` | `has_one = fee_wallet` on `config`; a lamport destination only. | `mut` |
| `close_pool.rs` | `vault` | seeds + the stored `vault_bump` pin it to `pool.vault`. | `mut, seeds = [VAULT_SEED, pool.key().as_ref()], bump = pool.vault_bump` |
| `close_pool.rs` | `fee_wallet` | `address = config.fee_wallet`. | `mut, address = config.fee_wallet @ MybarpoolError::FeeAccountMismatch` |
| `close_pool.rs` | `creator` | `address = pool.creator`. | `mut, address = pool.creator @ MybarpoolError::FeeAccountMismatch` |
| `close_pool.rs` | `destination_token_account?` | compared in the handler to the destination's ATA for the pool's mint. | `mut` |
| `close_sponsorship.rs` | `sponsor` | `address = sponsorship.wallet`, the rent's only destination. | `mut, address = sponsorship.wallet` |
| `create_pool.rs` | `vault` | seeds pin it to the pool; this handler funds or initialises it and only it. | `mut, seeds = [VAULT_SEED, pool.key().as_ref()], bump` |
| `create_pool.rs` | `wallet_override` | seeds pin it to the canonical address; decoded only when it holds this program's data. | `seeds = [OVERRIDE_SEED, creator.key().as_ref()], bump` |
| `create_pool.rs` | `slot_hashes` | `address = sysvar::slot_hashes::ID`. | `address = sysvar::slot_hashes::ID` |
| `create_pool.rs` | `integrator?` | compared in the handler to `params.integrator`, required iff `integrator_bps > 0`, not executable; never read further, never written. | `mut` |
| `draw.rs` | `var` | owner `ENTROPY_PROGRAM` by constraint, `== pool.var` and every field by the handler. | `owner = ENTROPY_PROGRAM @ MybarpoolError::VarNotEntropy` |
| `reclaim.rs` | `vault` | seeds + the stored `vault_bump` pin it to `pool.vault`. | `mut, seeds = [VAULT_SEED, pool.key().as_ref()], bump = pool.vault_bump` |
| `reclaim.rs` | `box_owner_token_account?` | compared to the owner's derived associated token account in the handler. SPL | `mut` |
| `reclaim_sponsorship.rs` | `vault` | seeds + the stored `vault_bump` pin it to `pool.vault`. | `mut, seeds = [VAULT_SEED, pool.key().as_ref()], bump = pool.vault_bump` |
| `reclaim_sponsorship.rs` | `sponsor_token_account?` | compared to the sponsor's derived associated token account in the handler. SPL | `mut` |
| `replace_var.rs` | `new_var` | owner `ENTROPY_PROGRAM` by constraint; every `set_var` check by the handler. | `owner = ENTROPY_PROGRAM @ MybarpoolError::VarNotEntropy` |
| `replace_var.rs` | `slot_hashes` | the SlotHashes sysvar by address; the handler requires no entry for `pool.var_end_at` (`SampleWindowOpen`). 2026-10-23. | `address = sysvar::slot_hashes::ID` |
| `return_boxes.rs` | `vault` | seeds + the stored `vault_bump` pin it to `pool.vault`. | `mut, seeds = [VAULT_SEED, pool.key().as_ref()], bump = pool.vault_bump` |
| `return_sponsorship.rs` | `vault` | seeds + the stored `vault_bump` pin it to `pool.vault`. | `mut, seeds = [VAULT_SEED, pool.key().as_ref()], bump = pool.vault_bump` |
| `return_sponsorship.rs` | `sponsor` | `address = sponsorship.wallet`, the only destination a return can use. | `mut, address = sponsorship.wallet` |
| `return_sponsorship.rs` | `sponsor_token_account?` | compared to the sponsor's derived associated token account in the handler. | `mut` |
| `sample_var.rs` | `var` | owner `ENTROPY_PROGRAM` by constraint, `== pool.var` and every field by the | `mut, owner = ENTROPY_PROGRAM @ MybarpoolError::VarNotEntropy` |
| `sample_var.rs` | `slot_hashes` | the SlotHashes sysvar by address; read by Entropy's `Sample` and again by this | `address = sysvar::slot_hashes::ID` |
| `sample_var.rs` | `entropy_program` | the Entropy program by address (PROGRAM §1 `ENTROPY_PROGRAM`), executable; the | `address = ENTROPY_PROGRAM, executable` |
| `set_var.rs` | `var` | owner `ENTROPY_PROGRAM` by constraint; length, discriminator and every field by | `owner = ENTROPY_PROGRAM @ MybarpoolError::VarNotEntropy` |
| `settle.rs` | `vault` | seeds + the stored `vault_bump` pin it to `pool.vault`. | `mut, seeds = [VAULT_SEED, pool.key().as_ref()], bump = pool.vault_bump` |
| `settle.rs` | `winner` | compared in the handler to `pool.owners[winning box]` (`WinnerMismatch`). | `mut` |
| `settle.rs` | `fee_wallet` | `address = config.fee_wallet`. | `mut, address = config.fee_wallet @ MybarpoolError::FeeAccountMismatch` |
| `settle.rs` | `creator` | `address = pool.creator`. | `mut, address = pool.creator @ MybarpoolError::FeeAccountMismatch` |
| `settle.rs` | `integrator?` | compared in the handler to `pool.integrator` when the pool has one. | `mut` |
| `settle.rs` | `winner_token_account?` | compared in the handler to the winner's ATA for the pool's mint and token program. | `mut` |
| `settle.rs` | `fee_token_account?` | compared in the handler to `fee_wallet`'s ATA. | `mut` |
| `settle.rs` | `creator_token_account?` | compared in the handler to the creator's ATA. | `mut` |
| `settle.rs` | `integrator_token_account?` | compared in the handler to the integrator's ATA when the pool has an integrator. | `mut` |
| `split.rs` | `vault` | seeds + the stored `vault_bump` pin it to `pool.vault`. | `mut, seeds = [VAULT_SEED, pool.key().as_ref()], bump = pool.vault_bump` |
| `sponsor.rs` | `vault` | seeds + the stored `vault_bump` pin it to `pool.vault`. | `mut, seeds = [VAULT_SEED, pool.key().as_ref()], bump = pool.vault_bump` |
| `settle.rs`, `close_pool.rs`, `return_boxes.rs`, `return_sponsorship.rs`, `split.rs`, `reclaim.rs`, `reclaim_sponsorship.rs` | `memo_program?` | the SPL Memo program by address, and executable; `None` on SOL pools, required on SPL pools by the handler (`ConstraintAccountIsNone`); CPI'd with no accounts before a transfer to a Token-2022 account whose `MemoTransfer` extension requires one (§5.4). 2026-10-23. | `address = MEMO_PROGRAM, executable` |

The handler-checked ones, in detail: `gate_key?` in `buy` is compared to `pool.gate_key` and
required to sign, inside `gate()` after the count and cap checks (§4.3; `GateKeyNotSigner`
for absent, wrong or not signing); `var` / `new_var` in `set_var`, `replace_var`, `sample_var`,
`draw` are owner-checked by constraint and then decoded field by field (`VarNot*` errors);
every `*_token_account?` is compared to the derived associated token account of its wallet
for the pool's mint (`RequireKeysEqViolated` on a mismatch) and created idempotently when
missing; `destination_token_account?` in `close_pool` likewise for the destination.

**`address =` / `has_one` destinations:** `fee_wallet` is `config.fee_wallet` (`has_one` on
`config` or `address = config.fee_wallet`); `creator` is `pool.creator`; `integrator` is
`pool.integrator`; `sponsor` is `sponsorship.wallet`; a box owner is matched to `pool.owners`
in the handler (`NotOwner` / the owner set of a batch). The winner is never an input the
program trusts: `settle` recomputes it from the stored axes and the posted score and refuses
a different wallet (`WinnerMismatch`).

**CPI targets, all fixed:** `system_program` (`Program<'info, System>`), the pool's token
program (`Interface<'info, TokenInterface>` checked against `pool.token_program`, which was
copied from the config's `TokenRule` at creation), the associated-token program
(`Program<'info, AssociatedToken>`), `ENTROPY_PROGRAM` (`address = ENTROPY_PROGRAM,
executable` in `sample_var`; the `Var` accounts are `owner = ENTROPY_PROGRAM`), and the
program itself for `emit_cpi!`. No instruction takes a caller-supplied program as a CPI
target.

## 5. Lints

OtterSec `anchor-lints` at `d8116dd` through cargo-dylint, every lint enabled, warnings as
errors: `arbitrary_cpi_call`, `ata_should_use_init_if_needed`, `cpi_no_result`,
`direct_lamport_cpi_dos`, `duplicate_mutable_accounts`, `example_lint`,
`missing_account_field_init`, `missing_account_reload`, `missing_mut_constraint`,
`missing_owner_check`, `missing_signer_validation`, `overconstrained_seed_account`,
`pda_signer_account_overlap`, `unsafe_pyth_price_account`.

Two lints misfire on this code. Each `allow` below was removed in turn and the lint run; the
ones that no longer fired were deleted, so every remaining `allow` is a confirmed false
positive that still fires at the pinned commit. The two reproductions are small enough to
file upstream.

**`missing_mut_constraint`.** The lint reads a MIR temporary derived from a *read* of a field
of an Anchor account struct as a write to that account and asks for `#[account(mut)]`.
Reproduction (ten lines; fires on `config`):

```rust
#[program] pub mod repro { use super::*;
    pub fn read_only(ctx: Context<ReadOnly>) -> Result<()> {
        require!(!ctx.accounts.config.paused, MyError::Paused); Ok(())
    } }
#[account] pub struct Config { pub paused: bool }
#[derive(Accounts)] pub struct ReadOnly<'info> {
    #[account(seeds = [b"config"], bump)] pub config: Account<'info, Config> }
#[error_code] pub enum MyError { Paused }
```

Where it is allowed (each site reads `config`, `game`, a mint, or the gate key, and writes
none of them): `src/instructions/buy.rs` (`handle_buy`, `gate`), `close_pool.rs`,
`create_game.rs`, `create_pool.rs`, `draw.rs`, `initialize.rs`, `mint_check.rs`,
`set_wallet_override.rs`, `settle.rs`, `sponsor.rs`, `update_config.rs`;
`src/state/config.rs` (`PlatformConfig::validate`), `src/state/game.rs` (`GameRecord`'s
method); and the fuzz crate's `model.rs`, `mutate.rs`, `oracle.rs`, which decode the
program's state to judge it and own no instruction at all.

**`arbitrary_cpi_call`.** A CPI whose program id arrives as a function parameter is reported
as user-controlled even when every caller passes a `Program<'info, T>` (a fixed address by
type) or an `Interface` the handler has checked. The report is attached to the *handler* the
lint started its analysis from, not to the helper, so the allow sits on the four handlers that
reach the vault's outbound helpers through `payout.rs` and on their `lib.rs` entry points
(each root is analysed on its own; both are needed): `close_pool`, `split`,
`return_sponsorship`, `reclaim_sponsorship`. Reproduction (fires on `helper`'s CPI):

```rust
#[program] pub mod repro { use super::*;
    pub fn pay(ctx: Context<Pay>, amount: u64) -> Result<()> {
        helper(&ctx.accounts.vault, &ctx.accounts.to, &ctx.accounts.system_program.to_account_info(), amount)
    } }
pub fn helper<'info>(from: &AccountInfo<'info>, to: &AccountInfo<'info>, system_program: &AccountInfo<'info>, amount: u64) -> Result<()> {
    system_program::transfer(CpiContext::new(*system_program.key,
        system_program::Transfer { from: from.clone(), to: to.clone() }), amount)
}
#[derive(Accounts)] pub struct Pay<'info> {
    #[account(mut)] pub vault: SystemAccount<'info>, #[account(mut)] pub to: SystemAccount<'info>,
    pub system_program: Program<'info, System> }
```

One more thing a reviewer should know about this lint set: its type matching is on the
*printed* path of a type, and `Pubkey` in the 3.x Solana crates is an alias of
`solana_address::Address`. Until this step no module in the crate named
`anchor_lang::prelude::Pubkey` in a signature, rustc printed the type as
`solana_address::Address`, and `arbitrary_cpi_call` saw no pubkey anywhere — a clean run
that was blind. `src/allowlist.rs` (`leaf(wallet: &Pubkey)`) changed how rustc prints the
type, the lint woke up, and the allows above (and the deletion of nine others that stopped
firing for the same reason) followed. Treat a clean `anchor-lints` run as necessary, not
sufficient.

## 6. Dependencies

**The compiled program's tree** (`cargo tree -p mybarpool --target bpfel-unknown-none -e
normal`; 185 distinct crates, `(*)` marks a subtree already shown):

```text
mybarpool v0.1.0 (/workspaces/mybarpool-public/programs/mybarpool)
├── anchor-lang v1.2.0
│   ├── anchor-attribute-access-control v1.2.0 (proc-macro)
│   │   ├── proc-macro2 v1.0.107
│   │   │   └── unicode-ident v1.0.26
│   │   ├── quote v1.0.47
│   │   │   └── proc-macro2 v1.0.107 (*)
│   │   └── syn v2.0.119
│   │       ├── proc-macro2 v1.0.107 (*)
│   │       ├── quote v1.0.47 (*)
│   │       └── unicode-ident v1.0.26
│   ├── anchor-attribute-account v1.2.0 (proc-macro)
│   │   ├── anchor-syn v1.2.0
│   │   │   ├── bs58 v0.5.1
│   │   │   ├── heck v0.3.3
│   │   │   │   └── unicode-segmentation v1.13.3
│   │   │   ├── proc-macro2 v1.0.107 (*)
│   │   │   ├── quote v1.0.47 (*)
│   │   │   ├── serde v1.0.229
│   │   │   │   ├── serde_core v1.0.229
│   │   │   │   └── serde_derive v1.0.229 (proc-macro)
│   │   │   │       ├── proc-macro2 v1.0.107 (*)
│   │   │   │       ├── quote v1.0.47 (*)
│   │   │   │       └── syn v3.0.6
│   │   │   │           ├── proc-macro2 v1.0.107 (*)
│   │   │   │           ├── quote v1.0.47 (*)
│   │   │   │           └── unicode-ident v1.0.26
│   │   │   ├── sha2 v0.11.0
│   │   │   │   ├── cfg-if v1.0.5
│   │   │   │   ├── cpufeatures v0.3.1
│   │   │   │   └── digest v0.11.3
│   │   │   │       ├── block-buffer v0.12.1
│   │   │   │       │   └── hybrid-array v0.4.15
│   │   │   │       │       └── typenum v1.20.1
│   │   │   │       ├── const-oid v0.10.2
│   │   │   │       └── crypto-common v0.2.2
│   │   │   │           └── hybrid-array v0.4.15 (*)
│   │   │   ├── syn v2.0.119 (*)
│   │   │   └── thiserror v1.0.69
│   │   │       └── thiserror-impl v1.0.69 (proc-macro)
│   │   │           ├── proc-macro2 v1.0.107 (*)
│   │   │           ├── quote v1.0.47 (*)
│   │   │           └── syn v2.0.119 (*)
│   │   ├── proc-macro2 v1.0.107 (*)
│   │   ├── quote v1.0.47 (*)
│   │   └── syn v2.0.119 (*)
│   ├── anchor-attribute-constant v1.2.0 (proc-macro)
│   │   ├── anchor-syn v1.2.0 (*)
│   │   ├── quote v1.0.47 (*)
│   │   └── syn v2.0.119 (*)
│   ├── anchor-attribute-error v1.2.0 (proc-macro)
│   │   ├── anchor-syn v1.2.0 (*)
│   │   ├── quote v1.0.47 (*)
│   │   └── syn v2.0.119 (*)
│   ├── anchor-attribute-event v1.2.0 (proc-macro)
│   │   ├── anchor-syn v1.2.0 (*)
│   │   ├── proc-macro2 v1.0.107 (*)
│   │   ├── quote v1.0.47 (*)
│   │   └── syn v2.0.119 (*)
│   ├── anchor-attribute-program v1.2.0 (proc-macro)
│   │   ├── anchor-lang-idl v0.1.4
│   │   │   ├── anchor-lang-idl-spec v0.1.0
│   │   │   │   ├── anyhow v1.0.104
│   │   │   │   └── serde v1.0.229 (*)
│   │   │   ├── anyhow v1.0.104
│   │   │   ├── heck v0.3.3 (*)
│   │   │   ├── serde v1.0.229 (*)
│   │   │   ├── serde_json v1.0.151
│   │   │   │   ├── itoa v1.0.18
│   │   │   │   ├── memchr v2.8.3
│   │   │   │   ├── serde_core v1.0.229
│   │   │   │   └── zmij v1.0.23
│   │   │   └── sha2 v0.10.9
│   │   │       ├── cfg-if v1.0.5
│   │   │       ├── cpufeatures v0.2.17
│   │   │       └── digest v0.10.7
│   │   │           ├── block-buffer v0.10.4
│   │   │           │   └── generic-array v0.14.7
│   │   │           │       └── typenum v1.20.1
│   │   │           └── crypto-common v0.1.7
│   │   │               ├── generic-array v0.14.7 (*)
│   │   │               └── typenum v1.20.1
│   │   ├── anchor-syn v1.2.0 (*)
│   │   ├── anyhow v1.0.104
│   │   ├── heck v0.3.3 (*)
│   │   ├── proc-macro2 v1.0.107 (*)
│   │   ├── quote v1.0.47 (*)
│   │   └── syn v2.0.119 (*)
│   ├── anchor-derive-accounts v1.2.0 (proc-macro)
│   │   ├── anchor-syn v1.2.0 (*)
│   │   ├── quote v1.0.47 (*)
│   │   └── syn v2.0.119 (*)
│   ├── anchor-derive-serde v1.2.0 (proc-macro)
│   │   ├── anchor-syn v1.2.0 (*)
│   │   ├── proc-macro-crate v3.5.0
│   │   │   └── toml_edit v0.25.15+spec-1.1.0
│   │   │       ├── indexmap v2.14.2
│   │   │       │   ├── equivalent v1.0.2
│   │   │       │   └── hashbrown v0.17.1
│   │   │       ├── toml_datetime v1.1.1+spec-1.1.0
│   │   │       ├── toml_parser v1.1.3+spec-1.1.0
│   │   │       │   └── winnow v1.0.4
│   │   │       └── winnow v1.0.4
│   │   ├── proc-macro2 v1.0.107 (*)
│   │   ├── quote v1.0.47 (*)
│   │   └── syn v2.0.119 (*)
│   ├── anchor-derive-space v1.2.0 (proc-macro)
│   │   ├── proc-macro2 v1.0.107 (*)
│   │   ├── quote v1.0.47 (*)
│   │   └── syn v2.0.119 (*)
│   ├── anchor-lang-error v1.2.0
│   │   ├── anchor-attribute-error v1.2.0 (proc-macro) (*)
│   │   ├── borsh v1.8.1
│   │   │   └── borsh-derive v1.8.1 (proc-macro)
│   │   │       ├── once_cell v1.21.4
│   │   │       ├── proc-macro-crate v3.5.0 (*)
│   │   │       ├── proc-macro2 v1.0.107 (*)
│   │   │       ├── quote v1.0.47 (*)
│   │   │       └── syn v3.0.6 (*)
│   │   ├── solana-msg v3.1.0
│   │   ├── solana-program-error v3.0.1
│   │   │   └── borsh v1.8.1 (*)
│   │   └── solana-pubkey v3.0.0
│   │       └── solana-address v1.1.0
│   │           └── solana-address v2.9.0
│   │               ├── borsh v1.8.1 (*)
│   │               ├── bytemuck v1.25.2
│   │               │   └── bytemuck_derive v1.12.1 (proc-macro)
│   │               │       ├── proc-macro2 v1.0.107 (*)
│   │               │       ├── quote v1.0.47 (*)
│   │               │       └── syn v3.0.6 (*)
│   │               ├── bytemuck_derive v1.12.1 (proc-macro) (*)
│   │               ├── five8 v1.0.0
│   │               │   └── five8_core v1.0.0
│   │               ├── five8_const v1.0.0
│   │               │   └── five8_core v1.0.0
│   │               ├── serde v1.0.229
│   │               │   ├── serde_core v1.0.229
│   │               │   └── serde_derive v1.0.229 (proc-macro) (*)
│   │               ├── serde_derive v1.0.229 (proc-macro) (*)
│   │               ├── sha2-const-stable v0.1.0
│   │               ├── solana-atomic-u64 v3.0.1
│   │               ├── solana-define-syscall v5.2.0
│   │               ├── solana-nullable v1.3.0
│   │               │   └── bytemuck v1.25.2 (*)
│   │               ├── solana-program-error v3.0.1 (*)
│   │               ├── solana-sanitize v3.0.1
│   │               └── solana-sha256-hasher v3.1.0
│   │                   ├── solana-define-syscall v4.0.1
│   │                   └── solana-hash v4.7.0
│   │                       ├── bytemuck v1.25.2 (*)
│   │                       ├── bytemuck_derive v1.12.1 (proc-macro) (*)
│   │                       ├── five8 v1.0.0 (*)
│   │                       ├── serde v1.0.229 (*)
│   │                       └── serde_derive v1.0.229 (proc-macro) (*)
│   ├── base64 v0.21.7
│   ├── bincode v1.3.3
│   │   └── serde v1.0.229 (*)
│   ├── borsh v1.8.1 (*)
│   ├── bytemuck v1.25.2 (*)
│   ├── const-crypto v0.3.0
│   │   ├── keccak-const v0.2.0
│   │   └── sha2-const-stable v0.1.0
│   ├── solana-account-info v3.1.1
│   │   ├── solana-address v2.9.0 (*)
│   │   ├── solana-program-error v3.0.1 (*)
│   │   └── solana-program-memory v3.1.0
│   │       └── solana-define-syscall v4.0.1
│   ├── solana-clock v3.2.1
│   │   └── solana-clock v4.0.0
│   │       ├── serde v1.0.229 (*)
│   │       ├── serde_derive v1.0.229 (proc-macro) (*)
│   │       ├── solana-get-sysvar v1.0.0
│   │       │   ├── solana-address v2.9.0 (*)
│   │       │   └── solana-program-error v3.0.1 (*)
│   │       ├── solana-sdk-ids v3.1.0
│   │       │   └── solana-address v2.9.0 (*)
│   │       ├── solana-sdk-macro v3.0.1 (proc-macro)
│   │       │   ├── bs58 v0.5.1
│   │       │   ├── proc-macro2 v1.0.107 (*)
│   │       │   ├── quote v1.0.47 (*)
│   │       │   └── syn v2.0.119 (*)
│   │       └── solana-sysvar-id v3.1.0
│   │           ├── solana-address v2.9.0 (*)
│   │           └── solana-sdk-ids v3.1.0 (*)
│   ├── solana-cpi v3.1.0
│   │   ├── solana-account-info v3.1.1 (*)
│   │   ├── solana-instruction v3.5.1
│   │   │   ├── solana-instruction v4.0.0
│   │   │   │   ├── bincode v1.3.3 (*)
│   │   │   │   ├── serde v1.0.229 (*)
│   │   │   │   ├── serde_derive v1.0.229 (proc-macro) (*)
│   │   │   │   └── solana-pubkey v4.4.0
│   │   │   │       └── solana-address v2.9.0 (*)
│   │   │   └── solana-instruction-error v2.5.0
│   │   │       ├── num-traits v0.2.19
│   │   │       └── solana-program-error v3.0.1 (*)
│   │   ├── solana-program-error v3.0.1 (*)
│   │   └── solana-pubkey v4.4.0 (*)
│   ├── solana-define-syscall v3.0.0
│   ├── solana-feature-gate-interface v3.1.0
│   │   ├── solana-program-error v3.0.1 (*)
│   │   ├── solana-pubkey v4.4.0 (*)
│   │   └── solana-sdk-ids v3.1.0 (*)
│   ├── solana-instruction v3.5.1 (*)
│   ├── solana-instructions-sysvar v3.0.1
│   │   ├── bitflags v2.13.2
│   │   ├── solana-account-info v3.1.1 (*)
│   │   ├── solana-instruction v3.5.1 (*)
│   │   ├── solana-instruction-error v2.5.0 (*)
│   │   ├── solana-program-error v3.0.1 (*)
│   │   ├── solana-sanitize v3.0.1
│   │   ├── solana-sdk-ids v3.1.0 (*)
│   │   ├── solana-serialize-utils v3.1.2
│   │   │   ├── solana-instruction-error v2.5.0 (*)
│   │   │   ├── solana-pubkey v4.4.0 (*)
│   │   │   └── solana-sanitize v3.0.1
│   │   └── solana-sysvar-id v3.1.0 (*)
│   ├── solana-invoke v0.5.0
│   │   ├── solana-account-info v3.1.1 (*)
│   │   ├── solana-define-syscall v3.0.0
│   │   ├── solana-instruction v3.5.1 (*)
│   │   ├── solana-program-entrypoint v3.1.1
│   │   │   ├── solana-account-info v3.1.1 (*)
│   │   │   ├── solana-define-syscall v4.0.1
│   │   │   ├── solana-program-error v3.0.1 (*)
│   │   │   └── solana-pubkey v4.4.0 (*)
│   │   └── solana-stable-layout v3.0.1
│   │       ├── solana-instruction v3.5.1 (*)
│   │       └── solana-pubkey v4.4.0 (*)
│   ├── solana-loader-v3-interface v6.1.1
│   │   ├── serde v1.0.229 (*)
│   │   ├── serde_bytes v0.11.19
│   │   │   └── serde_core v1.0.229
│   │   ├── serde_derive v1.0.229 (proc-macro) (*)
│   │   ├── solana-instruction v3.5.1 (*)
│   │   ├── solana-pubkey v4.4.0 (*)
│   │   ├── solana-sdk-ids v3.1.0 (*)
│   │   └── solana-system-interface v3.3.0
│   │       ├── num-traits v0.2.19
│   │       ├── serde v1.0.229 (*)
│   │       ├── serde_derive v1.0.229 (proc-macro) (*)
│   │       ├── solana-address v2.9.0 (*)
│   │       ├── solana-instruction v3.5.1 (*)
│   │       ├── solana-msg v3.1.0
│   │       └── solana-program-error v3.0.1 (*)
│   ├── solana-msg v3.1.0
│   ├── solana-program-entrypoint v3.1.1 (*)
│   ├── solana-program-error v3.0.1 (*)
│   ├── solana-program-memory v3.1.0 (*)
│   ├── solana-program-option v3.1.0
│   ├── solana-program-pack v3.1.0
│   │   └── solana-program-error v3.0.1 (*)
│   ├── solana-pubkey v3.0.0 (*)
│   ├── solana-sdk-ids v3.1.0 (*)
│   ├── solana-stake-interface v2.0.2
│   │   ├── num-traits v0.2.19
│   │   ├── serde v1.0.229 (*)
│   │   ├── serde_derive v1.0.229 (proc-macro) (*)
│   │   ├── solana-clock v3.2.1 (*)
│   │   ├── solana-cpi v3.1.0 (*)
│   │   ├── solana-instruction v3.5.1 (*)
│   │   ├── solana-program-error v3.0.1 (*)
│   │   ├── solana-pubkey v3.0.0 (*)
│   │   ├── solana-system-interface v2.0.0
│   │   │   ├── num-traits v0.2.19
│   │   │   ├── serde v1.0.229 (*)
│   │   │   ├── serde_derive v1.0.229 (proc-macro) (*)
│   │   │   ├── solana-instruction v3.5.1 (*)
│   │   │   ├── solana-msg v3.1.0
│   │   │   ├── solana-program-error v3.0.1 (*)
│   │   │   └── solana-pubkey v3.0.0 (*)
│   │   ├── solana-sysvar v3.1.1
│   │   │   ├── base64 v0.22.1
│   │   │   ├── bincode v1.3.3 (*)
│   │   │   ├── lazy_static v1.5.1
│   │   │   ├── serde v1.0.229 (*)
│   │   │   ├── serde_derive v1.0.229 (proc-macro) (*)
│   │   │   ├── solana-account-info v3.1.1 (*)
│   │   │   ├── solana-clock v3.2.1 (*)
│   │   │   ├── solana-epoch-rewards v3.2.0
│   │   │   │   ├── serde v1.0.229 (*)
│   │   │   │   ├── serde_derive v1.0.229 (proc-macro) (*)
│   │   │   │   ├── solana-get-sysvar v1.0.0 (*)
│   │   │   │   ├── solana-hash v4.7.0 (*)
│   │   │   │   ├── solana-sdk-ids v3.1.0 (*)
│   │   │   │   ├── solana-sdk-macro v3.0.1 (proc-macro) (*)
│   │   │   │   └── solana-sysvar-id v3.1.0 (*)
│   │   │   ├── solana-epoch-schedule v3.4.0
│   │   │   │   ├── serde v1.0.229 (*)
│   │   │   │   ├── serde_derive v1.0.229 (proc-macro) (*)
│   │   │   │   ├── solana-get-sysvar v1.0.0 (*)
│   │   │   │   ├── solana-program-error v3.0.1 (*)
│   │   │   │   ├── solana-sdk-ids v3.1.0 (*)
│   │   │   │   ├── solana-sdk-macro v3.0.1 (proc-macro) (*)
│   │   │   │   └── solana-sysvar-id v3.1.0 (*)
│   │   │   ├── solana-fee-calculator v3.4.0
│   │   │   │   ├── log v0.4.34
│   │   │   │   ├── serde v1.0.229 (*)
│   │   │   │   └── serde_derive v1.0.229 (proc-macro) (*)
│   │   │   ├── solana-hash v4.7.0 (*)
│   │   │   ├── solana-instruction v3.5.1 (*)
│   │   │   ├── solana-last-restart-slot v3.2.0
│   │   │   │   ├── serde v1.0.229 (*)
│   │   │   │   ├── serde_derive v1.0.229 (proc-macro) (*)
│   │   │   │   ├── solana-get-sysvar v1.0.0 (*)
│   │   │   │   ├── solana-sdk-ids v3.1.0 (*)
│   │   │   │   ├── solana-sdk-macro v3.0.1 (proc-macro) (*)
│   │   │   │   └── solana-sysvar-id v3.1.0 (*)
│   │   │   ├── solana-program-entrypoint v3.1.1 (*)
│   │   │   ├── solana-program-error v3.0.1 (*)
│   │   │   ├── solana-program-memory v3.1.0 (*)
│   │   │   ├── solana-pubkey v4.4.0 (*)
│   │   │   ├── solana-rent v3.1.0
│   │   │   │   ├── serde v1.0.229 (*)
│   │   │   │   ├── serde_derive v1.0.229 (proc-macro) (*)
│   │   │   │   ├── solana-sdk-ids v3.1.0 (*)
│   │   │   │   ├── solana-sdk-macro v3.0.1 (proc-macro) (*)
│   │   │   │   └── solana-sysvar-id v3.1.0 (*)
│   │   │   ├── solana-sdk-ids v3.1.0 (*)
│   │   │   ├── solana-sdk-macro v3.0.1 (proc-macro) (*)
│   │   │   ├── solana-slot-hashes v3.2.0
│   │   │   │   ├── serde v1.0.229 (*)
│   │   │   │   ├── serde_derive v1.0.229 (proc-macro) (*)
│   │   │   │   ├── solana-get-sysvar v1.0.0 (*)
│   │   │   │   ├── solana-hash v4.7.0 (*)
│   │   │   │   ├── solana-sdk-ids v3.1.0 (*)
│   │   │   │   └── solana-sysvar-id v3.1.0 (*)
│   │   │   ├── solana-slot-history v3.2.0
│   │   │   │   ├── bv v0.11.1
│   │   │   │   │   └── serde v1.0.229 (*)
│   │   │   │   ├── serde v1.0.229 (*)
│   │   │   │   ├── serde_derive v1.0.229 (proc-macro) (*)
│   │   │   │   ├── solana-get-sysvar v1.0.0 (*)
│   │   │   │   ├── solana-sdk-ids v3.1.0 (*)
│   │   │   │   └── solana-sysvar-id v3.1.0 (*)
│   │   │   └── solana-sysvar-id v3.1.0 (*)
│   │   └── solana-sysvar-id v3.1.0 (*)
│   ├── solana-system-interface v2.0.0 (*)
│   ├── solana-sysvar v3.1.1 (*)
│   ├── solana-sysvar-id v3.1.0 (*)
│   └── thiserror v1.0.69
│       └── thiserror-impl v1.0.69 (proc-macro) (*)
├── anchor-spl v1.2.0
│   ├── anchor-lang v1.2.0 (*)
│   ├── spl-associated-token-account-interface v2.0.0
│   │   ├── solana-instruction v3.5.1 (*)
│   │   └── solana-pubkey v3.0.0 (*)
│   ├── spl-token-2022-interface v2.1.0
│   │   ├── arrayref v0.3.9
│   │   ├── bytemuck v1.25.2 (*)
│   │   ├── num-derive v0.4.2 (proc-macro)
│   │   │   ├── proc-macro2 v1.0.107 (*)
│   │   │   ├── quote v1.0.47 (*)
│   │   │   └── syn v2.0.119 (*)
│   │   ├── num-traits v0.2.19
│   │   ├── num_enum v0.7.6
│   │   │   ├── num_enum_derive v0.7.6 (proc-macro)
│   │   │   │   ├── proc-macro-crate v3.5.0 (*)
│   │   │   │   ├── proc-macro2 v1.0.107 (*)
│   │   │   │   ├── quote v1.0.47 (*)
│   │   │   │   └── syn v2.0.119 (*)
│   │   │   └── rustversion v1.0.23 (proc-macro)
│   │   ├── solana-account-info v3.1.1 (*)
│   │   ├── solana-instruction v3.5.1 (*)
│   │   ├── solana-program-error v3.0.1 (*)
│   │   ├── solana-program-option v3.1.0
│   │   ├── solana-program-pack v3.1.0 (*)
│   │   ├── solana-pubkey v3.0.0 (*)
│   │   ├── solana-sdk-ids v3.1.0 (*)
│   │   ├── solana-zk-sdk v4.0.0
│   │   │   ├── aes-gcm-siv v0.11.1
│   │   │   │   ├── aead v0.5.2
│   │   │   │   │   ├── crypto-common v0.1.7
│   │   │   │   │   │   ├── generic-array v0.14.7
│   │   │   │   │   │   │   └── typenum v1.20.1
│   │   │   │   │   │   ├── rand_core v0.6.4
│   │   │   │   │   │   │   └── getrandom v0.2.17
│   │   │   │   │   │   │       └── cfg-if v1.0.5
│   │   │   │   │   │   └── typenum v1.20.1
│   │   │   │   │   └── generic-array v0.14.7 (*)
│   │   │   │   ├── aes v0.8.4
│   │   │   │   │   ├── cfg-if v1.0.5
│   │   │   │   │   └── cipher v0.4.4
│   │   │   │   │       ├── crypto-common v0.1.7 (*)
│   │   │   │   │       └── inout v0.1.4
│   │   │   │   │           └── generic-array v0.14.7 (*)
│   │   │   │   ├── cipher v0.4.4 (*)
│   │   │   │   ├── ctr v0.9.2
│   │   │   │   │   └── cipher v0.4.4 (*)
│   │   │   │   ├── polyval v0.6.2
│   │   │   │   │   ├── cfg-if v1.0.5
│   │   │   │   │   ├── opaque-debug v0.3.1
│   │   │   │   │   └── universal-hash v0.5.1
│   │   │   │   │       ├── crypto-common v0.1.7 (*)
│   │   │   │   │       └── subtle v2.6.1
│   │   │   │   ├── subtle v2.6.1
│   │   │   │   └── zeroize v1.9.0
│   │   │   │       └── zeroize_derive v1.5.0 (proc-macro)
│   │   │   │           ├── proc-macro2 v1.0.107 (*)
│   │   │   │           ├── quote v1.0.47 (*)
│   │   │   │           └── syn v2.0.119 (*)
│   │   │   ├── base64 v0.22.1
│   │   │   ├── bincode v1.3.3 (*)
│   │   │   ├── bytemuck v1.25.2 (*)
│   │   │   ├── bytemuck_derive v1.12.1 (proc-macro) (*)
│   │   │   ├── curve25519-dalek v4.1.3
│   │   │   │   ├── cfg-if v1.0.5
│   │   │   │   ├── digest v0.10.7
│   │   │   │   │   ├── block-buffer v0.10.4
│   │   │   │   │   │   └── generic-array v0.14.7 (*)
│   │   │   │   │   ├── crypto-common v0.1.7 (*)
│   │   │   │   │   └── subtle v2.6.1
│   │   │   │   ├── rand_core v0.6.4 (*)
│   │   │   │   ├── serde v1.0.229 (*)
│   │   │   │   ├── subtle v2.6.1
│   │   │   │   └── zeroize v1.9.0 (*)
│   │   │   ├── itertools v0.12.1
│   │   │   │   └── either v1.18.0
│   │   │   ├── merlin v3.0.0
│   │   │   │   ├── byteorder v1.5.0
│   │   │   │   ├── keccak v0.1.6
│   │   │   │   ├── rand_core v0.6.4 (*)
│   │   │   │   └── zeroize v1.9.0 (*)
│   │   │   ├── num-derive v0.4.2 (proc-macro) (*)
│   │   │   ├── num-traits v0.2.19
│   │   │   ├── rand v0.8.8
│   │   │   │   ├── rand_chacha v0.3.1
│   │   │   │   │   ├── ppv-lite86 v0.2.21
│   │   │   │   │   │   └── zerocopy v0.8.59
│   │   │   │   │   └── rand_core v0.6.4 (*)
│   │   │   │   └── rand_core v0.6.4 (*)
│   │   │   ├── serde v1.0.229 (*)
│   │   │   ├── serde_derive v1.0.229 (proc-macro) (*)
│   │   │   ├── serde_json v1.0.151
│   │   │   │   ├── itoa v1.0.18
│   │   │   │   ├── memchr v2.8.3
│   │   │   │   ├── serde_core v1.0.229
│   │   │   │   └── zmij v1.0.23
│   │   │   ├── sha3 v0.10.9
│   │   │   │   ├── digest v0.10.7 (*)
│   │   │   │   └── keccak v0.1.6
│   │   │   ├── solana-derivation-path v3.0.0
│   │   │   │   ├── derivation-path v0.2.0
│   │   │   │   ├── qstring v0.7.2
│   │   │   │   │   └── percent-encoding v2.3.2
│   │   │   │   └── uriparse v0.6.4
│   │   │   │       ├── fnv v1.0.7
│   │   │   │       └── lazy_static v1.5.1
│   │   │   ├── solana-instruction v3.5.1 (*)
│   │   │   ├── solana-pubkey v3.0.0 (*)
│   │   │   ├── solana-sdk-ids v3.1.0 (*)
│   │   │   ├── solana-seed-derivable v3.0.0
│   │   │   │   └── solana-derivation-path v3.0.0 (*)
│   │   │   ├── solana-seed-phrase v3.0.0
│   │   │   │   ├── hmac v0.12.1
│   │   │   │   │   └── digest v0.10.7 (*)
│   │   │   │   ├── pbkdf2 v0.11.0
│   │   │   │   │   └── digest v0.10.7 (*)
│   │   │   │   └── sha2 v0.10.9
│   │   │   │       ├── cfg-if v1.0.5
│   │   │   │       └── digest v0.10.7 (*)
│   │   │   ├── solana-signature v3.6.0
│   │   │   │   ├── five8 v1.0.0 (*)
│   │   │   │   └── solana-sanitize v3.0.1
│   │   │   ├── solana-signer v3.0.1
│   │   │   │   ├── solana-pubkey v4.4.0 (*)
│   │   │   │   ├── solana-signature v3.6.0 (*)
│   │   │   │   └── solana-transaction-error v3.4.0
│   │   │   │       ├── solana-instruction-error v2.5.0 (*)
│   │   │   │       └── solana-sanitize v3.0.1
│   │   │   ├── subtle v2.6.1
│   │   │   ├── thiserror v2.0.21
│   │   │   │   └── thiserror-impl v2.0.21 (proc-macro)
│   │   │   │       ├── proc-macro2 v1.0.107 (*)
│   │   │   │       ├── quote v1.0.47 (*)
│   │   │   │       └── syn v3.0.6 (*)
│   │   │   └── zeroize v1.9.0 (*)
│   │   ├── spl-pod v0.7.4
│   │   │   ├── borsh v1.8.1 (*)
│   │   │   ├── bytemuck v1.25.2 (*)
│   │   │   ├── bytemuck_derive v1.12.1 (proc-macro) (*)
│   │   │   ├── num-derive v0.4.2 (proc-macro) (*)
│   │   │   ├── num-traits v0.2.19
│   │   │   ├── num_enum v0.7.6 (*)
│   │   │   ├── solana-program-error v3.0.1 (*)
│   │   │   ├── solana-program-option v3.1.0
│   │   │   ├── solana-pubkey v3.0.0 (*)
│   │   │   ├── solana-zero-copy v1.3.0
│   │   │   │   ├── borsh v1.8.1 (*)
│   │   │   │   ├── bytemuck v1.25.2 (*)
│   │   │   │   └── bytemuck_derive v1.12.1 (proc-macro) (*)
│   │   │   ├── solana-zk-sdk v4.0.0 (*)
│   │   │   └── thiserror v2.0.21 (*)
│   │   ├── spl-token-confidential-transfer-proof-extraction v0.5.1
│   │   │   ├── bytemuck v1.25.2 (*)
│   │   │   ├── solana-account-info v3.1.1 (*)
│   │   │   ├── solana-curve25519 v3.1.14
│   │   │   │   ├── bytemuck v1.25.2 (*)
│   │   │   │   ├── bytemuck_derive v1.12.1 (proc-macro) (*)
│   │   │   │   ├── curve25519-dalek v4.1.3 (*)
│   │   │   │   ├── subtle v2.6.1
│   │   │   │   └── thiserror v2.0.21 (*)
│   │   │   ├── solana-instruction v3.5.1 (*)
│   │   │   ├── solana-instructions-sysvar v3.0.1 (*)
│   │   │   ├── solana-msg v3.1.0
│   │   │   ├── solana-program-error v3.0.1 (*)
│   │   │   ├── solana-pubkey v3.0.0 (*)
│   │   │   ├── solana-sdk-ids v3.1.0 (*)
│   │   │   ├── solana-zk-sdk v4.0.0 (*)
│   │   │   ├── spl-pod v0.7.4 (*)
│   │   │   └── thiserror v2.0.21 (*)
│   │   ├── spl-token-confidential-transfer-proof-generation v0.5.1
│   │   │   ├── curve25519-dalek v4.1.3 (*)
│   │   │   ├── solana-zk-sdk v4.0.0 (*)
│   │   │   └── thiserror v2.0.21 (*)
│   │   ├── spl-token-group-interface v0.7.2
│   │   │   ├── bytemuck v1.25.2 (*)
│   │   │   ├── num-derive v0.4.2 (proc-macro) (*)
│   │   │   ├── num-traits v0.2.19
│   │   │   ├── num_enum v0.7.6 (*)
│   │   │   ├── solana-address v2.9.0 (*)
│   │   │   ├── solana-instruction v3.5.1 (*)
│   │   │   ├── solana-nullable v1.3.0 (*)
│   │   │   ├── solana-program-error v3.0.1 (*)
│   │   │   ├── solana-zero-copy v1.3.0 (*)
│   │   │   ├── spl-discriminator v0.5.2
│   │   │   │   ├── bytemuck v1.25.2 (*)
│   │   │   │   ├── solana-program-error v3.0.1 (*)
│   │   │   │   ├── solana-sha256-hasher v3.1.0 (*)
│   │   │   │   └── spl-discriminator-derive v0.2.0 (proc-macro)
│   │   │   │       ├── quote v1.0.47 (*)
│   │   │   │       ├── spl-discriminator-syn v0.2.1
│   │   │   │       │   ├── proc-macro2 v1.0.107 (*)
│   │   │   │       │   ├── quote v1.0.47 (*)
│   │   │   │       │   ├── sha2 v0.10.9 (*)
│   │   │   │       │   ├── syn v2.0.119 (*)
│   │   │   │       │   └── thiserror v1.0.69 (*)
│   │   │   │       └── syn v2.0.119 (*)
│   │   │   └── thiserror v2.0.21 (*)
│   │   ├── spl-token-metadata-interface v0.8.0
│   │   │   ├── borsh v1.8.1 (*)
│   │   │   ├── num-derive v0.4.2 (proc-macro) (*)
│   │   │   ├── num-traits v0.2.19
│   │   │   ├── solana-borsh v3.0.2
│   │   │   │   └── borsh v1.8.1 (*)
│   │   │   ├── solana-instruction v3.5.1 (*)
│   │   │   ├── solana-program-error v3.0.1 (*)
│   │   │   ├── solana-pubkey v3.0.0 (*)
│   │   │   ├── spl-discriminator v0.5.2 (*)
│   │   │   ├── spl-pod v0.7.4 (*)
│   │   │   ├── spl-type-length-value v0.9.1
│   │   │   │   ├── bytemuck v1.25.2 (*)
│   │   │   │   ├── num-derive v0.4.2 (proc-macro) (*)
│   │   │   │   ├── num-traits v0.2.19
│   │   │   │   ├── num_enum v0.7.6 (*)
│   │   │   │   ├── solana-account-info v3.1.1 (*)
│   │   │   │   ├── solana-program-error v3.0.1 (*)
│   │   │   │   ├── solana-zero-copy v1.3.0 (*)
│   │   │   │   ├── spl-discriminator v0.5.2 (*)
│   │   │   │   └── thiserror v2.0.21 (*)
│   │   │   └── thiserror v2.0.21 (*)
│   │   ├── spl-type-length-value v0.9.1 (*)
│   │   └── thiserror v2.0.21 (*)
│   └── spl-token-interface v2.0.0
│       ├── arrayref v0.3.9
│       ├── bytemuck v1.25.2 (*)
│       ├── num-derive v0.4.2 (proc-macro) (*)
│       ├── num-traits v0.2.19
│       ├── num_enum v0.7.6 (*)
│       ├── solana-instruction v3.5.1 (*)
│       ├── solana-program-error v3.0.1 (*)
│       ├── solana-program-option v3.1.0
│       ├── solana-program-pack v3.1.0 (*)
│       ├── solana-pubkey v3.0.0 (*)
│       ├── solana-sdk-ids v3.1.0 (*)
│       └── thiserror v2.0.21 (*)
├── solana-keccak-hasher v3.1.0
│   ├── solana-define-syscall v4.0.1
│   └── solana-hash v4.7.0 (*)
├── solana-sdk-ids v3.1.0 (*)
└── solana-sha256-hasher v3.1.0 (*)
```

Direct dependencies: `anchor-lang` 1.2.0 (`event-cpi`, `init-if-needed`), `anchor-spl` 1.2.0
(`token`, `token_2022`, `associated_token`), `solana-sha256-hasher` 3.1 (the `hashv`
syscall, §6.1 and §6.4), `solana-sdk-ids` 3.1 (the SlotHashes sysvar id),
`solana-keccak-hasher` 3.1 (Entropy's formulas, §4.4). This step added nothing to this tree;
its additions are dev-side (the `fuzz-fixtures` feature on the program's dev-dependencies;
the `fuzz/` crate with `mollusk-svm-fuzz-fixture`, `mollusk-svm-programs-token`, `proptest`).

**`cargo audit`** (RustSec database as of this commit): 0 vulnerabilities; 4 `unmaintained`
warnings, every one transitive and the upstream owner's to replace, ignored in
`.cargo/audit.toml` with the path recorded — `bincode` 1.3.3 (RUSTSEC-2025-0141, through
`anchor-lang`), `derivative` 2.2.0 (RUSTSEC-2024-0388) and `paste` 1.0.15
(RUSTSEC-2024-0436) (both through the `ark-*` crates under `solana-poseidon` ←
`solana-syscalls`, dev-side here via Mollusk), `libsecp256k1` 0.7.2 (RUSTSEC-2025-0161,
`solana-syscalls`, dev-side). Added 2026-10-24, after this commit: `crypto-bigint` 0.5.5
(RUSTSEC-2026-0387, a timing-variability vulnerability patched only in the 0.7 line), reached
through `solana-syscalls` → `solana-secp256k1-recover` → `k256` 0.13, dev-side only — it is
in no built program's tree — with no patched version on that path until Agave moves to `k256`
0.14; ignored with the path recorded. Added 2026-12-16: `curve25519-dalek` 4.1.3
(RUSTSEC-2026-0620, wrong scalar multiplication in the AVX-512 backend on x86_64, patched in
5.1.0), reached host-side through `solana-address`, `solana-curve25519`, `solana-zk-sdk` and
`spl-token-confidential-transfer-proof-generation` — it is absent from the program's SBPF v3
dependency tree, where the same operations are syscalls — with no patched version those
paths can take. In the 4.x line a nightly compiler is what selects that backend, and every
host build and test here uses the stable toolchain `rust-toolchain.toml` pins, which is the
advisory's workaround; ignored with the path recorded. A seventh warning, or a vulnerability
on a path that reaches the compiled program, fails the Lints workflow. **`npm audit`**:
0 vulnerabilities
with and without dev dependencies; no ignores.

Dependabot opens version PRs on both the program and the SDK; a person reads every one (the
pins are deliberate and a major is never merged without a toolchain decision).

## 7. Compute and size

Every row of `compute_units.md` with the client-side limit DESIGN §10.4 prescribes
(`measured × 1.2 + 30,000` for the instructions a wallet may append). A row above 1,000,000
after the rule would be a finding; the worst is 368,733, a quarter of the 1.4 M transaction
maximum. Regenerated 2026-10-24 after the six-slot config and the audit fixes: every
instruction that reads the config pays about 680 CU more for the larger account, `initialize`
and `update_config_full` about 6,000 more for six rules, and an SPL payout to an existing
token account no longer runs the no-op `create_idempotent` (§8), which is where the two
`atas_exist` rows fall. Regenerated again 2026-11-10: `create_pool` pays 125 CU more for
its optional integrator account, and a `settle` that pays an integrator about 600 more for
the rent comparison (§9); the `set_var`, `replace_var`, `draw` and `return_boxes` rows moved
with the 2026-11-02 draw grace and are first measured here.

| Row | CU | Limit to set |
|---|---|---|
| `initialize` | 26,387 | 61,664 |
| `update_config_full` | 21,502 | 55,802 |
| `set_wallet_override_create` | 13,839 | 46,606 |
| `set_wallet_override_update` | 11,499 | 43,798 |
| `close_wallet_override` | 10,070 | 42,084 |
| `create_game` | 15,733 | 48,879 |
| `update_kickoff` | 11,619 | 43,942 |
| `post_scores_q1` | 11,630 | 43,956 |
| `post_scores_final` | 11,642 | 43,970 |
| `mark_game` | 11,076 | 43,291 |
| `create_pool_sol` | 43,921 | 82,705 |
| `create_pool_sol_5_boxes` | 50,011 | 90,013 |
| `create_pool_spl` | 53,673 | 94,407 |
| `create_pool_sol_integrator` | 44,160 | 82,992 |
| `buy_1` | 28,652 | 64,382 |
| `buy_3` | 29,030 | 64,836 |
| `buy_25th_locks` | 30,620 | 66,744 |
| `buy_spl_1` | 30,770 | 66,924 |
| `sponsor_new` | 28,676 | 64,411 |
| `sponsor_box_new` | 28,710 | 64,452 |
| `sponsor_top_up` | 26,279 | 61,534 |
| `rotate_gate_key` | 11,263 | 43,515 |
| `buy_link_sol` | 28,854 | 64,624 |
| `buy_allowlist_sol_depth_1` | 29,052 | 64,862 |
| `buy_allowlist_sol_depth_10` | 30,904 | 67,084 |
| `buy_allowlist_sol_depth_32` | 35,412 | 72,494 |
| `close_counter` | 7,251 | 38,701 |
| `set_var` | 17,604 | 51,124 |
| `sample_var` | 29,773 | 65,727 |
| `sample_var_already_sampled` | 14,493 | 47,391 |
| `draw` | 20,702 | 54,842 |
| `replace_var` | 18,276 | 51,931 |
| `settle_q1_sol` | 27,350 | 62,820 |
| `settle_q2_sol` | 22,865 | 57,438 |
| `settle_q4_sol` | 22,866 | 57,439 |
| `settle_q1_final_only` | 21,849 | 56,218 |
| `settle_q1_sol_integrator` | 29,846 | 65,815 |
| `settle_q1_sol_integrator_redirected` | 29,862 | 65,834 |
| `settle_q1_ore` | 106,669 | 158,002 |
| `settle_q1_ore_atas_exist` | 42,814 | 81,376 |
| `close_pool_sol` | 18,251 | 51,901 |
| `close_pool_ore` | 50,220 | 90,264 |
| `return_boxes_first_sol_2_owners` | 30,215 | 66,258 |
| `return_boxes_25_owners_sol` | 136,070 | 193,284 |
| `return_boxes_ore_3_owners_atas_missing` | 107,743 | 159,291 |
| `return_boxes_ore_9_owners_atas_missing` | 282,278 | 368,733 |
| `return_boxes_ore_11_owners_atas_exist` | 122,289 | 176,746 |
| `return_sponsorship_sol` | 23,649 | 58,378 |
| `return_sponsorship_ore_ata_missing` | 49,295 | 89,154 |
| `cancel_pool_open` | 17,768 | 51,321 |
| `split_first_sol_3_owners` | 32,719 | 69,262 |
| `split_ore_3_owners_atas_missing` | 107,545 | 159,054 |
| `reclaim_sol_open` | 21,446 | 55,735 |
| `reclaim_ore_locked_ata_missing` | 44,322 | 83,186 |
| `reclaim_sponsorship_sol` | 23,245 | 57,894 |
| `close_sponsorship` | 14,588 | 47,505 |

**Transaction size and the instruction trace, measured on localnet** (Step 7 and the
lifecycle scripts): a SOL `return_boxes` of 24 owners with the counter is 1,247 bytes, over
the 1,232-byte packet, so the keeper pages SOL returns at twelve owners (851 and 819 bytes for
a full pool). An SPL page whose token accounts must be created costs seven inner instructions
per owner against the runtime's trace limit of 64; the bench row above measures nine owners as
a single instruction (`return_boxes_ore_9_owners_atas_missing`, 282,278 CU), but a real
transaction also carries the compute-budget instruction the page needs, and the ninth owner
takes the trace to 65: `tests/lifecycle/04-postponed-after-draw.test.ts` shows the nine-owner
page refused with "Max instruction trace length exceeded" and pages eight, eight, eight and
one (269,747 CU for an eight-owner page). Eleven owners fit when their token accounts exist
(`return_boxes_ore_11_owners_atas_exist`). The gated `buy` grows by about 200 CU per proof
entry (depth 1 → 32: 29,819 → 36,179).

## 8. Known limits and decisions a reviewer will ask about

- **`OverrideRequired` (6023) is reserved and never raised.** The override slot is a required
  account of `create_pool` and `buy` (§3.6), so it cannot be omitted; the number stays because
  the list is frozen in declaration order. `FeesAlreadyPaid` (6047) was reserved the same way
  through the settlement step and is raised by the return paths since.
- **Box positions are program-assigned** (§6.1) from the most recent SlotHashes entry: a
  buyer chooses a count, never a position, so no position has better odds before the draw.
  `boxIndex` is 0-based on-chain; people see 1–25, converted once in the SDK.
- **The allowlist tree** (§6.4) is sha256 with a `0x00` leaf prefix and a `0x01` node prefix,
  children hashed in bytewise order (a proof carries sibling hashes only), the wallet list
  sorted and deduplicated so a root is recomputable from a published list. At most 32 proof
  entries, checked before the fold. The SDK builds roots and proofs; the program only
  verifies; `packages/shared/src/vectors/allowlist.json` cross-tests the two.
- **The gate key is a bearer credential.** Anyone the link is forwarded to can buy; that is
  the intended behaviour for a bar, and `allowlist` exists for when it is not.
  `rotate_gate_key` kills a leaked link. The creator's `initial_boxes` at creation are not
  gated (the creator sets the gate in that instruction); every later `buy`, the creator's
  included, is.
- **`create_idempotent` on an associated-token payment, unless the account is already a token
  account for the mint.** A payee's token account may be closed between purchase and payout;
  the program recreates it (rent from the transaction payer) rather than fail a settlement or
  return. A wrong account in the slot is refused before the create (`RequireKeysEqViolated`).
  The create is skipped when the derived address already holds an initialised token account
  for the pool's mint under the pool's token program, whoever owns it now (2026-10-24 audit
  A1): on the legacy Token program an ATA has no `ImmutableOwner`, so a payee can
  `SetAuthority(AccountOwner)` it away, after which the ATA program's create fails with
  `InvalidOwner`; with the create always run, one ORE payee could have held every payout of
  the pool. The transfer goes to the derived address regardless, so the payee has paid whoever
  they gave the account to. `vault::is_token_account_for` is the check; tests
  `ore_settle_pays_a_derived_ata_whose_owner_was_reassigned` (the PoC, now expecting success)
  and `ore_settle_with_a_foreign_token_account_at_the_derived_address_still_fails`.
- **A SOL ladder has a rent floor.** A SOL payout to a wallet that holds nothing at that
  moment (a buyer who emptied it since) creates the account, and the runtime refuses an
  account left below `minimum_balance(0)`, 890,880 lamports (650,240 at mainnet's rate), so a
  share under that floor to such a wallet fails the whole instruction until the wallet is
  funded or the batch leaves it out. Every amount but one is set by the admin's ladder. The
  smallest of those is a split's `unpaid_prize_pool / 25`: on the launch ladder (0.05 SOL
  minimum) a split after Q1 pays about 35,000,000 lamports a box, forty times the floor, and
  the least any pool can pay is 10,625,000 (an `Even` pool at the 15 % maximum fee, suspended
  after Q3), twelve times; the creator fee is 62,500,000 and the smallest prize 212,500,000.
  A `min_price` of 1,000,000 lamports or less would put a split share under the floor. The
  admin keeps the SOL ladder well above that; no program check, since the floor depends on the
  preset, the quarter and the rent schedule, and on SPL pools there is none (the ATA's rent is
  the payer's). The one amount the ladder does not bound is the integrator fee, whose rate
  and wallet are the pool creator's: 1 bps of the smallest pool is 125,000 lamports, and an
  empty integrator wallet would have held the pool's first prize and every later one. Since
  the 2026-11-10 audit `settle` pays an integrator fee the integrator's account could not
  hold to `fee_wallet` instead (§9).
- **A Squads-wrapped `update_config` carries one or two token rules.** With six rules the
  full-params instruction is about 1,017 bytes of inner message, beyond what a legacy
  transaction can wrap in a Squads proposal; a rule is 98 bytes plus the option byte, so the
  runbook writes one or two slots per proposal. `initialize` is called directly by the upgrade
  authority (703 bytes of data; a legacy transaction of about 1,044 bytes with the ORE mint
  alone, 1,172 with five mints; the limit is 1,232).
- **No `Paused` check on returns and settlements.** The pause flag blocks the three inflows
  and nothing else, so an incident response can never trap funds (ARCHITECTURE › Trust model).
- **The keeper's SPL page is eight owners when token accounts must be created** (see §7),
  not the nine the bench row suggests; the program accepts any batch length and every return
  is idempotent through the `returned` bitmap.
- **Reclaim is measured from `scheduled_kickoff`**, not `recorded_kickoff`, so an
  `update_kickoff` can never push the thirty-day window out (§10 Timing).
- **`settle` on a suspended game is refused** (`GameSuspended` 6070, 2026-10-24 audit A2),
  however many quarters are posted: a quarter posted but unsettled at the mark is split with
  the rest. Before this, a settle attempt stopped at `ScoresNotPosted` only because no score
  follows a suspension, and a posted-but-unsettled quarter left the keeper a choice between
  settling it and splitting it.
- **The draw closes ten minutes after kickoff** — `DRAW_GRACE` past the earlier of
  `scheduled_kickoff` and `recorded_kickoff` (`DrawAfterKickoff` 6069; 2026-10-24 audit D1
  closed it at kickoff itself, the 2026-11-02 grace moved it) — not at the first score post.
  The binding is what must precede kickoff: `set_var` and `replace_var` read the game record
  and refuse from then on (`VarAfterKickoff` 6071), so the commit is fixed before the game has
  a shape and the grace only lets a bound pool's sample, reveal and `draw` land; the grace is
  shorter than `MIN_QUARTER_SECONDS`, so `DrawAfterScores` stays behind it. A pool that locks
  too late for the binding, or whose draw misses the grace, is returned (`return_boxes`'
  undrawn arm: at kickoff with no `Var` bound, else when the grace ends). The keeper can still veto one sample
  window by closing its own `Var` inside it (Entropy lets the authority `Close` at any time;
  nobody can sample a closed account) and have the admin replace it after: the same
  best-of-three ARCHITECTURE › Randomness discloses, by another route, visible as a
  `VarReplaced` event and a count on the pool; the keeper runbook treats a `Var` that vanished
  before its sample as an incident.
- **The `Var` is read after the `Sample` CPI** in `sample_var` through `reload`-equivalent
  re-decoding of the raw account (the only post-CPI read in the program), and `draw` verifies
  the revealed seed against the commit the program recorded at `set_var`, so an upgrade of
  the Entropy deployment cannot change a draw's outcome.
- **Mollusk's post-execution rent check** reports an account left below its rent-exempt
  minimum as a failure where the runtime would reject the transaction; the vault helpers never
  take a SOL vault below its own minimum (`return_boxes_is_atomic_when_the_vault_is_short`),
  and the fuzzer classifies that report separately.

## 9. Pre-audit review

Before the 2026-10-23 audit the whole program was read once more against the
specification, instruction by instruction, with the money rules of PROGRAM §10 and the
randomness argument of ARCHITECTURE › Randomness as the two yardsticks. It found no place
where code and specification disagree. Three things were changed as a result — the program's
one unfreeze since the snapshot above, two hunks in `src/` plus doc comments, with no new
instruction, account, event or error and the schema snapshot byte-identical — and the rest is
listed here for the auditor's attention.

### Fixed in this review

- **The owner batch never pays the default pubkey.** `return_boxes` and `split` take a list of
  owners and pay each one the boxes `owners[b] == owner` still outstanding (§4.6: the list
  "decides which owners, never how much or to where"). The default pubkey is the program's
  unsold-box marker, so a batch entry naming it collected every unsold box; on a SOL pool the
  runtime refused the credit (the System program's key is read-only), on an SPL pool it would
  have paid the price of each unsold box into an associated token account owned by a key
  nobody can sign for. `Pool::unreturned_boxes_of` now returns nothing for the default pubkey,
  before anything is derived or created, and both instructions go through it. Tests
  (`tests/returns.rs`): the default-key batch on ORE and SOL succeeds with `returned == 0`, no
  event and the vault untouched, then repeats as `NothingToReturn`; the default key mixed into
  a real batch is ignored; `split` with a planted default owner pays nothing. With the guard
  reverted the ORE test moves ten boxes' worth of tokens out of the vault.
- **Six Token-2022 extensions are refused, not two.** `check_mint` refused `TransferFeeConfig`
  and `TransferHook`; it now also refuses `PermanentDelegate` (an authority that can move the
  vault's tokens without the program), `NonTransferable` (every payout transfer fails),
  `DefaultAccountState` (a new owner's ATA can be born frozen, so the payout to it fails) and
  `Pausable` (the mint authority can stop every transfer). The check is on the extension's
  presence at `initialize` and `update_config`, not on its current value, since each is one
  authority action away from breaking a payout. Tests (`tests/config.rs`): each of the six
  alone through both instructions, a refused one riding with `MetadataPointer`, and the
  harmless-looking values (zero fee, unset delegate, `Initialized` default state, unpaused) —
  all refused; each new arm fails its case when removed.
- **The platform's Entropy deployment fails `Sample` instead of recording a fallback.**
  Regolith's `Sample` looks up the `Var`'s `end_at` in `SlotHashes` and, when the lookup
  misses, records `keccak(end_at)` — a value anyone can compute — as the slot hash. The lookup
  misses in three cases, not one: after the window (the entry has aged out of the sysvar), on a
  skipped `end_at` (no block was produced in that slot), and in slot `end_at` itself (the
  sysvar never holds the current slot, and `Sample` only requires `slot >= end_at`). The third
  is a way for anyone to spoil a pool's draw in the one slot before the window opens. The
  platform's deployment (`war2wigz/entropy@5a869c8`, its fourth and last change against
  Regolith's source) fails that branch with `SlotHashUnavailable` (`2`) and writes nothing,
  so a `Var` whose window was missed stays unsampled and `replace_var` remains available. This
  program's `sample_var` still re-reads the `Var` after the CPI and requires `SlotHashes` to
  confirm the recorded hash (`SampleWindowMissed`), and `draw` still refuses the fallback value
  (`VarFallbackHash`), so a `Var` written by any other deployment is caught as before; those
  tests now plant the fallback, since the platform's deployment never writes it. Tests
  (`tests/draw.rs`): `sample_var` after the window and in slot `end_at` fail with `Custom(2)`
  and the `Var`'s `slot_hash` stays zero; a direct Entropy `Sample` behaves the same and
  succeeds one slot after `end_at`; the Surfpool draw suite runs the same against the loaded
  deployment. Against the previous fixture the three tests fail.

### Known and not changed

| Item | Effect | Smallest fix |
|---|---|---|
| A skipped `end_at` (no block in that slot) means the sample can never succeed and the draw needs `replace_var` from the admin. | Operational: the keeper must detect the miss at `end_at + 1`, alert, and the runbook must say who signs and how fast, with the two-replacement cap in view; three skips in a row ends in `cancel_pool`. | Written into the specification (ARCHITECTURE › Randomness: the base rate, the replacement path, the keeper sampling from `end_at + 1`); the keeper's detection and runbook follow in its own step. No program change. |
| `PlatformConfig::validate` refuses only a default `admin`, not a default `fee_wallet`, `score_authority` or `entropy_provider`. | With `fee_wallet` default the first prize on every pool fails at the fee transfer until `update_config`; the other two idle the keeper. Recoverable, no loss. | Three `require!`s beside the `admin` one, or leave it since `update_config` repairs all three in one call. |
| No two-step admin transfer: `update_config { admin }` takes effect at once. | A mistyped key leaves a config nobody can change. The multisig's proposal review is the mitigation; dry-run the proposal against a devnet config first. | A `pending_admin` field and an `accept_admin` instruction — a layout and instruction change, so after the audit. |
| `prize_pool`, `quarter_prize` and `unpaid_prize_pool` stay populated on a pool returned after zero-share settlements (e.g. a Q4-only pool suspended after Q1–Q3 settled). | None on money: nothing reads them on a `Returned` pool. An indexer that sums `unpaid_prize_pool` across statuses would be wrong; clients key off `status`. | A sentence in the specification: meaningful only in `Drawn`, `Settled`, `Split`. |
| `set_var`/`replace_var` accept any future `end_at`. | A keeper can park a pool in `Locked` with a far-off window; `replace_var` or `cancel_pool` undoes it. Keeper-trusted, recoverable. | Done 2026-10-23 for `set_var`: `end_at ≤ slot + VAR_END_AT_MAX_LEAD` (1,500 slots), `VarNotFresh` otherwise; needed once `replace_var` waits for the window to be gone. `replace_var` stays unbounded: the admin's, opened hours out for a multisig. |
| The §6.1 note on which slot hash positions the boxes was measured on Surfpool, which includes the current slot in `SlotHashes`; mainnet's newest entry is the previous produced slot. | None: the program reads the sysvar's newest entry either way and `BoxesBought` carries the positions; only the client-reproduction sentence was off by one. | Fixed in the specification; no code effect. |

### The 2026-10-23 internal audit

The pre-audit review above found no disagreement between code and specification; the audit
found three in what the program did *not* check, all in the draw, and they are the reason an
adversarial read by someone with no prior context is not the same as a careful re-read by the
author. The report ([`docs/audits/2026-10-23-internal-audit.md`](../../docs/audits/2026-10-23-internal-audit.md))
has the findings, the fixes and the tests; in one line each:

| Finding | Severity | Fix |
|---|---|---|
| The pool recorded the `Var`'s end slot and never compared it; the keeper, as the `Var`'s authority, could close and re-open it with a later end slot after seeing the first hash. | Blocker | `sample_var` and `draw` require `var.end_at == pool.var_end_at` (`VarEndAtMismatch`); `sample_var` proves the sysvar entry for the pool's slot, not the `Var`'s. |
| `replace_var` had no missed-window condition. | High | Takes `SlotHashes`; refused until `Clock.slot > var_end_at` and the entry is gone (`SampleWindowOpen`); with it, `end_at ≤ slot + 1,500` at `set_var`. |
| `draw` was allowed after scores were posted. | High | Takes `game` (`has_one`); `quarters_posted == 0` (`DrawAfterScores`). |
| A Token-2022 destination with `MemoTransfer` blocked `settle` and every later quarter. | High | The seven paying instructions take the Memo program on SPL pools and write a Memo first when the destination requires one. |
| `update_kickoff` had no lower bound. | Medium | Symmetric 72-hour bound. |
| `split` refused a pool `reclaim` had moved into `Split` unless the game was `Suspended`. | Medium | `Suspended` or already `Split`. |
| `security.txt` not in the binary. | Medium | `solana_security_txt!` in `lib.rs`. |
| Frozen destination / freeze authority not refused; one `Var` on two pools; keeper + leader collusion on `end_at`; no status-change event; a closed pool's address re-creatable. | Medium / Low | Documented (PROGRAM §5.4, ARCHITECTURE › Randomness, the report); none changes an instruction. |
| SOL dust underflow in `close_pool` under a raised rent; gate key equal to the program id; `has_one = game` untested on the return family. | Low | `saturating_sub`; `GateKeyMissing`; four tests. |

### The 2026-10-24 internal audit

Run on the six-token-slot change and, again, on the whole program, by four independent
reviewers with the same brief as the day before (config and admin; money; the draw; accounts
and access). The report is
[`docs/audits/2026-10-24-internal-audit.md`](../../docs/audits/2026-10-24-internal-audit.md);
in one line each:

| Finding | Severity | Fix |
|---|---|---|
| `draw` was accepted at any time before the first score *post*; the keeper holds the seed and posts the scores, so after kickoff it could reveal a pool's value knowing the real score and draw only the pools where a chosen box won, returning the rest. | High | `draw` requires `now < min(scheduled_kickoff, recorded_kickoff)` (`DrawAfterKickoff` 6069) and a `Scheduled` game; `return_boxes` returns a `Locked`, undrawn pool from that instant. |
| A legacy-Token payee could `SetAuthority(AccountOwner)` their derived ATA; `create_idempotent` then failed with `InvalidOwner` and held every payout of the pool. | High | The create is skipped when the destination is already a token account for the mint; the transfer still goes to the derived address. |
| `settle` on a `Suspended` game with a posted, unsettled quarter let the keeper choose settle-then-split or split alone. | Low | `GameSuspended` 6070. |
| PROGRAM §2's "an index is never reused for a different mint" was not enforced; `sponsor` reads `tokens[pool.token]` live, so a re-pointed slot changed existing pools' caps in another token's units; two slots could name one mint. | Low | `update_config` keeps a filled slot's mint (`InvalidConfig` otherwise, placeholder included); `validate()` requires non-default mints unique. |
| The keeper can veto a sample window by closing its `Var` inside it. | Low | Documented (above, ARCHITECTURE › Randomness, PROGRAM §4.4); the admin's replacement cap and events are the control. |
| §8 error list and three count assertions stale; a test comment; CU table in this file; `rotate_gate_key` has no status check; `reclaim_sponsorship` on `Settled` says `FeesAlreadyPaid` not `NotReturnable`. | Info | Fixed in the docs and tests; the two behaviours left as they are (harmless; cosmetic). |
| The fuzz harness's own tests had not compiled since `Pool` gained `sponsored_boxes` (CI ran the fuzzer, never `cargo test -p mybarpool-fuzz`); its O3 oracle judged a token account by its owner field alone, so the A1 fixture read as a violation. | Info | The oracle also permits a permitted wallet's associated token address (§5.4's rule); a fourth planted-bug test; the harness's tests run in the CI fuzz job. |

The money slice found nothing beyond two of the Infos, and re-verified that the 2026-10-23
fixes hold. No instruction's account list changed, so the schema snapshot was extended, not
re-frozen: two errors, 6069 and 6070, seventy-one in all.

### The 2026-11-02 draw grace

The kickoff close above returned every pool that filled in the last minute or two before
kickoff: the `Var` open, the 150-slot sample window and the reveal take about that long, and
a `Locked` pool at the whistle went back to its buyers. A full pool returned for want of time
alone is the wrong outcome for the people in it, and D1's reasoning — the seed holder could
read the game's shape before choosing which pools to draw — bears on choosing the commit, not
on finishing a draw whose commit is already on the pool. The change: `DRAW_GRACE` (600 s) in
§1; `draw` accepts until `min(scheduled_kickoff, recorded_kickoff) + DRAW_GRACE`
(`DrawAfterKickoff` from then); `set_var` and `replace_var` take the pool's game record and
refuse at or after that kickoff (`VarAfterKickoff` 6071), so a draw inside the grace can only
finish a binding made before the game had a shape; `return_boxes`' undrawn arm opens at kickoff
for a pool with no `Var` and when the grace ends for a bound one. The grace is shorter than
`MIN_QUARTER_SECONDS`, so the first post can never precede the window's end and
`DrawAfterScores` remains a backstop. What the grace does not change: a bound `Var`'s value is
fixed by its commit and the end slot's hash, neither chosen after kickoff; a missed window
inside the grace cannot be replaced (the admin's `replace_var` is refused too), so the pool
returns. Two account lists changed (`game` on `set_var` and `replace_var`), so the schema
snapshot was re-frozen; seventy-two errors in all. Mollusk: `draw_within_the_grace_past_kickoff_is_accepted_and_refused_once_it_ends`,
`draw_deadline_is_the_grace_past_the_earlier_of_the_scheduled_and_recorded_kickoff`,
`set_var_and_replace_var_at_or_after_kickoff_are_var_after_kickoff`,
`return_boxes_locked_undrawn_with_a_var_bound_waits_for_the_draw_grace`; localnet:
`returns.test.ts` item 7.

### The 2026-11-10 audit

One finding in the program's money path was fixed in the program; one mint check was added.

| Finding | Severity | Fix |
|---|---|---|
| The integrator is the pool creator's choice, and three choices made the pool's first `settle` impossible, and with it every prize until the thirty-day reclaim: this program's id (`settle` reads it as an absent optional account, `FeeAccountMismatch`), a key the runtime will not write-lock (a sysvar: `settle`'s `mut` fails), and on a SOL pool an empty wallet with a fee under the rent floor (125,000 lamports at 1 bps of the smallest pool; the runtime refuses the credit). | Blocker | `create_pool` takes the integrator as a writable account, required iff `integrator_bps > 0`, equal to `params.integrator` and not executable (`IntegratorMismatch`; `ConstraintMut` when the runtime demoted it). `settle` on a SOL pool pays an integrator fee that would leave the integrator's account under the rent-exempt minimum for its data length to `fee_wallet`, and `QuarterSettled` says so (`integrator_fee` 0, `platform_fee` carrying both). |
| `check_mint` accepted `ConfidentialTransferMint`; under it a holder can set their own token account to refuse non-confidential credits, which fails a payout to them and the instruction with it. | Medium | Refused with the other six (`UnsupportedMintExtension`). |

The redirect is decided at the integrator's leg, after the prize, the platform fee and the
creator fee have moved, so an integrator who is also the winner or the creator is judged on
the balance those left; it compares `lamports + integrator_fee` with
`Rent::minimum_balance(data_len)`, the runtime's own rule, and errs toward redirecting. The
creator leg and the prize leg carry no redirect: at the minimum price neither is within a
factor of twelve of the floor (§8). The pool's stored fees are untouched, so §3.4 and the
fuzz oracle's destination list (`fee_wallet` was already one of `settle`'s) hold as they
were. `create_pool`'s account list changed, so the schema snapshot was re-frozen; no new
error or event. Mollusk does not demote reserved keys when it compiles a message, so the
write-lock refusal is tested by passing the account read-only, as the runtime would.
Mollusk (`pools.rs`): `the_integrator_account_is_passed_exactly_when_the_pool_has_an_integrator`,
`this_program_as_the_integrator_is_refused`,
`an_integrator_the_runtime_will_not_write_lock_is_refused`,
`a_program_as_the_integrator_is_refused`,
`an_integrator_on_an_spl_pool_is_passed_the_same_way`; (`settle.rs`):
`an_integrator_fee_an_unfunded_integrator_could_not_hold_goes_to_the_fee_wallet`,
`an_integrator_emptied_between_create_and_settle_does_not_hold_the_prize`,
`a_funded_integrator_is_paid_a_fee_below_the_rent_floor`,
`the_rent_floor_is_the_integrator_accounts_own`,
`an_unfunded_integrator_is_paid_a_fee_that_makes_it_rent_exempt`,
`an_integrator_who_is_also_the_winner_is_judged_after_the_prize`,
`final_only_redirects_with_the_final_and_never_before`,
`ore_settle_pays_an_integrator_whose_wallet_holds_no_sol`; (`config.rs`):
`token_2022_extensions_that_break_transfers_are_unsupported_the_rest_are_fine`; localnet:
`pools.test.ts` item 2, `settlement.test.ts` item 4a.

## 10. Out of scope

The keeper (scores, settlement and return automation), the scores service and its two
sources, the Android app and the web app, the Entropy fork's own repository and audit trail
(`war2wigz/entropy`; this repository pins its commit and rebuilds its bytecode in CI), and
infrastructure. The SDK (`packages/shared`) is in scope only as the reference implementation
of §6 that the program's vector tests compare against.
