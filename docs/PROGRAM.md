# MyBarPool program specification

The mechanical specification of the on-chain program: every account, seed, field, instruction, check, state transition, event and error, plus the exact algorithms for box assignment, the digit draw and the winner. [ARCHITECTURE.md](ARCHITECTURE.md) says what the rules are and why; this file says precisely how the program implements them. Where the two seem to differ, the rule in ARCHITECTURE is the intent and this file has a bug: fix this file, and say so in the commit.

Conventions: all times are Unix seconds (`i64`) read from the Clock sysvar. All amounts are integer base units of the pool's token (`u64`). All arithmetic is checked; overflow is an error, never a wrap. Box indices are `0–24` inside the program and on-chain; every label a person sees is `index + 1`, converted once in `packages/shared`. Byte layouts are little-endian. PDAs use the seeds given; bumps are stored on the account.

## 1. Constants

Hard-coded in the program. Changing any of these is a program upgrade.

| Constant | Value | Meaning |
|---|---|---|
| `BOXES` | 25 | Boxes per pool |
| `LANES` | 5 | Positions per axis; lane `l` holds digits at positions `l` and `l + 5` |
| `QUARTERS` | 4 | Settlement periods; the fourth is the final score |
| `PLATFORM_BPS_MAX` | 500 | Ceiling on the platform share |
| `CREATOR_BPS_MAX` | 500 | Ceiling on the creator base share |
| `ADDON_BUDGET_BPS_MAX` | 500 | Ceiling on `creator_addon_bps + integrator_bps` |
| `TOTAL_BPS_MAX` | 1500 | Ceiling on platform + creator base + add-on budget |
| `MIN_QUARTER_SECONDS` | 900 | A quarter's worth of football takes at least this long in real time |
| `DRAW_GRACE` | 600 | Ten minutes past kickoff in which a pool whose `Var` was bound before kickoff can still be sampled and drawn; shorter than `MIN_QUARTER_SECONDS`, so it always ends before the first score can be posted (2026-11-02) |
| `KICKOFF_UPDATE_BOUND` | 259 200 | 72 hours; how far a recorded kickoff may move from the scheduled one |
| `RECLAIM_DELAY` | 2 592 000 | 30 days; abandoned-pool reclaim opens this long after the scheduled kickoff |
| `MAX_OWN_BOXES_ABSOLUTE` | 25 | Upper bound on any configured creator box cap |
| `ENTROPY_PROGRAM` | `ASo8r4EEFLPAMDk1w3XdKbEmq4c1GynbsHGa6RGG83fH` from Step 5b | The platform's deployment of the Entropy fork (ARCHITECTURE › Randomness); the id is fixed and published here before the deployment exists. Through Step 5 the constant is Regolith's `3jSkUuYBoJzQPMEzTvkDFXCZUBksPamrVhrnHR9igu2X`, the bytecode those tests run against; Step 5b moves it |
| `VAR_END_AT_MAX_LEAD` | 1 500 | Slots; how far ahead of the current slot a `Var`'s `end_at` may be when the keeper binds it with `set_var` (about five minutes at 200 ms; the keeper's own lead is 150). Without it a keeper could park a pool behind an end slot the admin cannot replace until it passes. `replace_var` is the admin's and is not bound by it: a replacement is opened for a multisig that needs hours to execute (2026-10-23 audit) |
| `VAR_REPLACEMENTS_MAX` | 2 | `replace_var` calls per pool (§4.4) |
| `MEMO_PROGRAM` | `MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr` | The SPL Memo program. Token-2022 lets an account's owner require a Memo before every incoming transfer; an SPL payout writes one when the destination asks for it (§5.4; 2026-10-23 audit) |

Payout presets, an enum with exactly three values. The program rejects any other discriminant.

| Preset | Discriminant | Q1 | Q2 | Q3 | Final |
|---|---|---|---|---|---|
| `Standard` | 0 | 20 | 20 | 20 | 40 |
| `Even` | 1 | 25 | 25 | 25 | 25 |
| `FinalOnly` | 2 | 0 | 0 | 0 | 100 |

## 2. Identifiers

### Game key
A game is identified on-chain by a canonical key, not by any source's ID, so the record does not depend on ESPN, Kalshi or Sportradar numbering:

```
GameKey { season: u16, week: u8, home: u8, away: u8 }
```

- `season`: the year the regular season starts in (2026 for the 2026–27 season).
- `week`: 1–18 regular season; 19 Wild Card, 20 Divisional, 21 Conference Championships, 22 Super Bowl. Preseason, if ever enabled, is 101–103 so it can never collide.
- `home`, `away`: index 0–31 into the team table in `packages/shared`, which is sorted by abbreviation and frozen; adding a team is a table change and a shared-package major version.

The mapping from each source's IDs to a `GameKey` lives in `packages/shared` and in the scores service. A rescheduled game keeps its key but gets a new `scheduled_kickoff`, so it gets a new record (below).

### Team table order
`ARI, ATL, BAL, BUF, CAR, CHI, CIN, CLE, DAL, DEN, DET, GB, HOU, IND, JAX, KC, LAC, LAR, LV, MIA, MIN, NE, NO, NYG, NYJ, PHI, PIT, SEA, SF, TB, TEN, WAS` = indices 0–31.

### Token index
`0` = SOL (native), `1` = SKR, `2` = ORE, `3`–`5` spare. The config holds one `TokenRule` per index (`TOKEN_COUNT` = 6); a pool stores the index and the mint. A slot without a token ships as a disabled placeholder (default mint and program, decimals 0, ladder `1 / 1 / 1`, `max_sponsorship` 1), which is how SKR shipped before its mint was known and how 3–5 ship at launch; a token is added by `update_config` writing that slot's rule with its mint account attached, not by an upgrade. An index is never reused for a different mint, and the program enforces it: `update_config` refuses a rule whose `mint` differs from the one a filled slot already names (back to a placeholder included), and the §3.1 invariants require every non-default mint to appear in one slot only. A token that is retired is disabled in place.

## 3. Accounts

Every account has an 8-byte Anchor discriminator and the fields below in order. The long-lived accounts (`PlatformConfig`, `GameRecord`, `Pool`) end with `reserved` padding so fields can be appended without a migration; the small accounts (`CreatorCounter`, `WalletOverride`, `Sponsorship`) have none, and a new field on one of them is a new account type. Sizes are the serialized sizes; rent follows from them. One exception on the record: `Sponsorship.boxes` (§3.7) was added on 2026-10-21, before the first deployment, while no account of any type existed on any cluster; the rule holds from launch.

### 3.1 `PlatformConfig` — seeds `["config"]`

One per deployment.

| Field | Type | Notes |
|---|---|---|
| `admin` | Pubkey | The Squads vault on mainnet |
| `score_authority` | Pubkey | The keeper's KMS key |
| `entropy_provider` | Pubkey | The Entropy provider whose `Var`s `set_var` accepts: the keeper's key, since the platform runs the provider on its own Entropy deployment (the Step 5 tests use Regolith's provider key `AKBXJ7jQ2DiqLQKzgPn791r1ZVNvLchTFH6kpesPAAWF`, read from the live ORE `Var`); changeable by `update_config` |
| `fee_wallet` | Pubkey | Platform fee destination (SOL directly; SPL to its ATA) |
| `platform_bps` | u16 | ≤ `PLATFORM_BPS_MAX`; initial 500 |
| `creator_bps` | u16 | ≤ `CREATOR_BPS_MAX`; initial 500 |
| `addon_budget_bps` | u16 | ≤ `ADDON_BUDGET_BPS_MAX`; initial 500 |
| `default_preset` | u8 | Which preset clients pre-select; initial 0 |
| `max_open_pools` | u8 | Per creator per game; initial 3 |
| `max_own_boxes` | u8 | Creator's boxes in own pool; initial 5 |
| `preseason_enabled` | bool | Initial false; `create_game` rejects weeks ≥ 101 when false |
| `paused` | bool | When true, `create_pool`, `buy` and `sponsor` fail; nothing else is affected |
| `tokens` | [TokenRule; 6] | Indexed by token index (§2); 98 bytes each at offsets 147, 245, 343, 441, 539, 637 |
| `bump` | u8 | Offset 735 |
| `reserved` | [u8; 256] | Offset 736 |

992 bytes (8-byte discriminator + 984).

`TokenRule`:

| Field | Type | Notes |
|---|---|---|
| `enabled` | bool | |
| `mint` | Pubkey | `Pubkey::default()` for SOL |
| `token_program` | Pubkey | Token or Token-2022; `Pubkey::default()` for SOL |
| `decimals` | u8 | 9 SOL, 11 ORE, SKR per mint |
| `min_price` | u64 | Base units |
| `step` | u64 | Base units |
| `max_price` | u64 | Base units |
| `max_sponsorship` | u64 | Per pool, base units; initial `25 × max_price` |

Invariants enforced on every write: `platform_bps + creator_bps + addon_budget_bps ≤ TOTAL_BPS_MAX`; `min_price ≥ 1`; `step ≥ 1`; `min_price ≤ max_price`; `(max_price − min_price) % step == 0`; `max_open_pools ≥ 1`; `1 ≤ max_own_boxes ≤ MAX_OWN_BOXES_ABSOLUTE`; `admin` is never the default pubkey (a zeroed admin would leave the config unchangeable); no two slots name the same non-default `mint` (§2).

Initial ladders: SOL `0.05 / 0.05 / 1`; SKR `100 / 100 / 5 000`; ORE `0.05 / 0.05 / 1` (in whole tokens; stored in base units).

### 3.2 `GameRecord` — seeds `["game", season u16, week u8, home u8, away u8, scheduled_kickoff i64]`

One per scheduled game. Created and rent-paid by the platform. Never closed.

| Field | Type | Notes |
|---|---|---|
| `key` | GameKey | |
| `scheduled_kickoff` | i64 | Seed value; never changes |
| `recorded_kickoff` | i64 | Starts equal to `scheduled_kickoff`; moved by `update_kickoff` |
| `status` | u8 | `GameStatus`; an enum in the program and the IDL, stored as its one-byte discriminant |
| `quarters_posted` | u8 | 0–4 |
| `home_score` | [u16; 4] | Cumulative home score at the end of Q1..Q3 and final |
| `away_score` | [u16; 4] | Same for away |
| `posted_at` | [i64; 4] | When each post landed |
| `final_had_overtime` | bool | Informational, set on the final post |
| `marked_at` | i64 | When `mark_game` last ran; 0 if never |
| `bump` | u8 | |
| `reserved` | [u8; 64] | |

`GameStatus`: `Scheduled = 0`, `Postponed = 1`, `Cancelled = 2`, `Suspended = 3`, `Final = 4`.

### 3.3 `Pool` — seeds `["pool", game_record, creator, nonce u64]`

`nonce` is chosen by the client (random `u64`); the PDA must not already exist. It exists only to let one creator have several pools on one game with no shared counter in the seed.

| Field | Type | Notes |
|---|---|---|
| `game` | Pubkey | The `GameRecord` |
| `creator` | Pubkey | |
| `nonce` | u64 | |
| `token` | u8 | Token index |
| `mint` | Pubkey | Copied from config at creation |
| `token_program` | Pubkey | Copied from config at creation |
| `vault` | Pubkey | The vault account (3.4) |
| `price` | u64 | Per box |
| `preset` | u8 | `PayoutPreset`; an enum in the program and the IDL, stored as its one-byte discriminant |
| `access_type` | u8 | `AccessType`: `Public = 0`, `Link = 1`, `Allowlist = 2`; an enum in the program and the IDL, one byte |
| `gate_key` | Pubkey | Required co-signer when `access_type == Link`; else default |
| `allowlist_root` | [u8; 32] | Merkle root when `access_type == Allowlist`; else zero |
| `creator_addon_bps` | u16 | 0–500 |
| `integrator` | Pubkey | Default when unset; otherwise the wallet `create_pool` was passed as an account (§4.3) |
| `integrator_bps` | u16 | 0–500; 0 when unset |
| `platform_fee` | u64 | Fixed at creation (§5.1) |
| `creator_fee` | u64 | Fixed at creation; base + add-on |
| `integrator_fee` | u64 | Fixed at creation |
| `status` | u8 | `PoolStatus`; an enum in the program and the IDL, stored as its one-byte discriminant |
| `sold` | u8 | Boxes sold, 0–25 |
| `owners` | [Pubkey; 25] | `Pubkey::default()` = unsold |
| `creator_boxes` | u8 | Boxes the creator holds in this pool |
| `sponsored_total` | u64 | Sum of all sponsorships |
| `sponsor_count` | u16 | Distinct sponsor wallets ever |
| `sponsorships_open` | u16 | `Sponsorship` accounts not yet closed |
| `var` | Pubkey | Entropy `Var` recorded at lock; default until then |
| `var_end_at` | u64 | The `Var`'s `end_at` as recorded by `set_var`; 0 until then |
| `sampled_slot` | u64 | Slot at which this program's `sample_var` ran; 0 until then |
| `sampled_hash` | [u8; 32] | The slot hash `sample_var` verified against `SlotHashes`; `draw` requires the `Var` still carries it |
| `var_replacements` | u8 | Admin `replace_var` calls so far; max 2 |
| `drawn` | bool | |
| `home_axis` | [u8; 10] | Shuffled digits; lane `l` = positions `l`, `l+5` |
| `away_axis` | [u8; 10] | |
| `prize_pool` | u64 | Fixed at the first settlement; 0 before |
| `quarter_prize` | [u64; 4] | Fixed at the first settlement |
| `quarters_settled` | u8 | 0–4 |
| `winning_box` | [u8; 4] | Per quarter; 255 until settled |
| `fees_paid` | bool | True once the first non-zero prize has been paid |
| `unpaid_prize_pool` | u64 | `prize_pool` minus prizes paid so far |
| `returned` | u32 | Bitmap over boxes: returned, split or reclaimed |
| `split_amount` | u64 | Per-box amount fixed when the pool enters `Split` or is first reclaimed after a payout |
| `cancelled_by_admin` | bool | |
| `abandoned` | bool | Set by the first `reclaim` or `reclaim_sponsorship` on a pool that was still `Open`, `Locked` or `Drawn` (§4.6); a pool the keeper had already moved to `Returned` or `Split` is not abandoned, however late its last box is reclaimed |
| `created_at` | i64 | |
| `locked_at` | i64 | 0 until locked |
| `bump` | u8 | |
| `vault_bump` | u8 | |
| `var_commit` | [u8; 32] | The `Var`'s `commit` as recorded by `set_var` / `replace_var`; `draw` requires `keccak(var.seed)` to equal it. Added in Step 5b out of `reserved`, here, after `vault_bump`, so no earlier offset moves |
| `sponsored_boxes` | u32 | Bit `i` set when box `i` carries a sponsor's mark (`sponsor_box`, §4.3); one sponsor per box; never cleared. Added 2026-10-21 out of `reserved`, after `var_commit` |
| `reserved` | [u8; 92] | 128 through Step 5, 96 through 2026-10-21 |

`PoolStatus`: `Open = 0`, `Locked = 1`, `Drawn = 2`, `Settled = 3`, `Returned = 4`, `Split = 5`. "Live" is not a program state: clients derive it as `Drawn` with `now ≥ game.recorded_kickoff`.

`prize_pool`, `quarter_prize` and `unpaid_prize_pool` are meaningful once set in `Drawn`, and in `Settled` and `Split`. A pool whose first settlements moved nothing (a `FinalOnly` preset through Q3) and that was then returned keeps them populated; nothing in the program reads them on a `Returned` pool, and a client or indexer keys off `status`, never off these fields.

Size: 8 (discriminator) + 800 (owners) + 542 (the other fields: 8 pubkeys, 10 u64s, the arrays and flags) + 92 (reserved) = 1,442 bytes (`Pool::SIZE`, `getPoolSize()`). Rent ≈ 0.008 SOL at mainnet's 5 080 lamports per byte (SIMD-0437-2, active since epoch 1033; a 1,442-byte account is (128 + 1,442) × 5 080 = 7,975,600 lamports). The vault adds ≈ 0.00065 SOL (system account) or ≈ 0.0015 SOL (token account); the counter ≈ 0.001 SOL. Measured values are recorded in the Step 4 `NOTES.md`; the app's "Creation fee" label uses the measured total.

### 3.4 Vault — seeds `["vault", pool]`

- SOL pools: a system-program-owned account at the PDA, holding lamports. Transfers out are `system_program::transfer` signed with the vault seeds. It must hold its own rent-exempt minimum at all times; that minimum is paid by the creator at creation and is part of the creation fee, and it is what closes to the rent destination at `close_pool`.
- SPL pools: a token account at the PDA for the pool's mint, `owner = pool` PDA. Transfers out are `transfer_checked` signed with the pool seeds. The mint's own token program (Token or Token-2022, from `TokenRule.token_program`) is used throughout.

Vault balance invariants, checked in tests, not enforced by the program (SOL: the balance above the vault's own rent-exempt minimum): while `Open`/`Locked`/`Drawn` before the first settlement, `sold × price + sponsored_total`; after the first settlement, `unpaid_prize_pool`, plus `platform_fee + creator_fee + integrator_fee` while `fees_paid` is still false (a `FinalOnly` pool through Q3: its first three settlements move nothing, so the fees are still in the vault until the final pays them). The dust `prize_pool − Σ quarter_prize` is inside `unpaid_prize_pool` (§4.5 only ever subtracts prizes paid from it), so a `Settled` pool's `unpaid_prize_pool` equals the dust, and that is what `close_pool` sweeps. In `Returned`, `price × (sold − popcount(returned))` plus the `amount` of every `Sponsorship` account still open (`sponsored_total` and `sponsor_count` are history and are never decremented; §4.6). In `Split`, `unpaid_prize_pool`: §4.6 subtracts every split share paid from it, so once all 25 boxes are paid it is what the first `split` or after-payout `reclaim` found minus `25 × split_amount`, at most 24 base units, the dust `close_pool` sweeps.

### 3.5 `CreatorCounter` — seeds `["counter", creator, game_record]`

| Field | Type | Notes |
|---|---|---|
| `creator` | Pubkey | |
| `game` | Pubkey | |
| `open_count` | u8 | Pools in `Open` |
| `bump` | u8 | |

Created by `create_pool` when absent (creator pays rent), incremented there, decremented whenever one of the creator's pools on that game leaves `Open` (lock, first return call, admin cancel, first reclaim or sponsorship reclaim; the §4.6 instructions take it as an optional account that is required exactly on that call). Closed by `close_counter` when `open_count == 0`; rent to `fee_wallet`.

### 3.6 `WalletOverride` — seeds `["override", wallet]`

| Field | Type | Notes |
|---|---|---|
| `wallet` | Pubkey | |
| `max_open_pools` | u8 | ≥ 1 |
| `max_own_boxes` | u8 | 1 ≤ … ≤ `MAX_OWN_BOXES_ABSOLUTE` |
| `bump` | u8 | |

Admin-created. When present it replaces both config values for that wallet. The slot at `["override", creator]` is a required account of `create_pool` and `buy` (seeds-checked, so the canonical address is the only one accepted); the program reads it only when it holds this program's data and otherwise uses the config's two values. A client therefore cannot omit an existing override to escape a lower limit, and `OverrideRequired` is never raised (§8).

### 3.7 `Sponsorship` — seeds `["sponsorship", pool, wallet]`

| Field | Type | Notes |
|---|---|---|
| `pool` | Pubkey | |
| `wallet` | Pubkey | The sponsor; the only possible return destination |
| `amount` | u64 | Cumulative |
| `bump` | u8 | |
| `boxes` | u32 | Bit `i` set when this sponsor's mark is on box `i` (`sponsor_box`, §4.3); 25 bits used. Display only: the money is `amount` |

85 bytes. Created by the first `sponsor` or `sponsor_box` from that wallet (sponsor pays rent), topped up by later ones, closed by `return_sponsorship` (return path) or `close_sponsorship` (committed path), rent to `wallet` in both cases. A sponsored box is not a purchase: the box keeps its owner and its prizes, and the sponsor's amount is in the prize pool like any sponsorship. Pool sponsorship (`sponsor`, no mark) and box sponsorship (`sponsor_box`, a mark on one box) are the same account and the same money; the mark is the only difference.

## 4. Instructions

Each entry: who signs, what is checked, what changes, what is emitted. "Admin" is `config.admin`; "keeper" is `config.score_authority`. Every instruction that touches a pool also takes `config` and the pool's `game` unless stated. Every error is one from §8.

### 4.1 Administration

**`initialize(params)`** — signer: the deploying key, which becomes `admin` until changed. "The deploying key" is the program's upgrade authority, checked against the `ProgramData` account of this program (its `upgrade_authority_address`), so nobody else can create the single `["config"]` account first.
Creates `PlatformConfig` with the given fields; enforces the §3.1 invariants. `params.tokens` is all six rules; the optional accounts `mint_1` … `mint_5` carry the mint of each rule at index 1–5 that names one (index 0 is SOL), checked against the rule's key, program and decimals and for the §5.4 extensions. Emits `ConfigUpdated`.

**`update_config(params)`** — signer: admin.
Any subset of: `admin`, `score_authority`, `entropy_provider`, `fee_wallet`, `platform_bps`, `creator_bps`, `addon_budget_bps`, `default_preset`, `max_open_pools`, `max_own_boxes`, `preseason_enabled`, `paused`, and any `TokenRule` (`params.tokens` is `[Option<TokenRule>; 6]`; `Some` replaces that slot whole, and a slot whose rule names a mint needs the matching `mint_1` … `mint_5` account, checked as in `initialize` — the way a token is added to a spare slot). A slot that already names a mint keeps it: a rule with any other `mint`, the default included, is `InvalidConfig` (§2; `sponsor` reads `tokens[pool.token].max_sponsorship` live, so a re-pointed slot would judge existing pools' caps in another token's units — 2026-10-24 audit). Enforces the §3.1 invariants; bps may go down or up but never above the constants. Emits `ConfigUpdated` with the full new config. Existing pools are untouched: their fee amounts and price are on their own account.

**`set_wallet_override(wallet, max_open_pools, max_own_boxes)`** — signer: admin. Creates or updates `WalletOverride`. Emits `OverrideSet`.

**`close_wallet_override(wallet)`** — signer: admin. Closes it; rent to admin. Emits `OverrideClosed`.

### 4.2 Games

**`create_game(key, scheduled_kickoff)`** — signer: keeper; payer: keeper.
Checks: `scheduled_kickoff > now` (`KickoffInPast`); `key.week` is 1–22, or 101–103 with `preseason_enabled`; `home != away`; both < 32 (each `InvalidGameKey`). `paused` is not consulted (§3.1). Creates `GameRecord` with `recorded_kickoff = scheduled_kickoff`, `status = Scheduled`. Emits `GameCreated`.

**`update_kickoff(new_time)`** — signer: keeper.
Checks, all required, in this order: `status == Scheduled` (`GameNotScheduled`); `quarters_posted == 0` and `now < recorded_kickoff` (both `KickoffUpdateTooLate`); `new_time > now` (`KickoffInPast`); `scheduled_kickoff − KICKOFF_UPDATE_BOUND ≤ new_time ≤ scheduled_kickoff + KICKOFF_UPDATE_BOUND` (`KickoffOutOfBounds`; the bound is symmetric and from the scheduled kickoff, never the recorded one — without the lower side the keeper could pull a game days away to "now + 1", stopping its sales and making its pools returnable at once; 2026-10-23 audit). Sets `recorded_kickoff = new_time`. Emits `KickoffUpdated { old, new }`. Earlier moves are allowed under the same checks; `new_time == recorded_kickoff` is accepted and still emits.

**`post_scores(quarter, home, away, is_final, had_overtime)`** — signer: keeper. `quarter` is 1–4; `had_overtime` must be `false` unless `is_final`.
Checks, in this order: `status == Scheduled` (`GameNotScheduled`, so a terminal record is inert whatever the arguments); `quarter == quarters_posted + 1` (`QuarterOutOfOrder`: a repeat, a skip, 0 or above 4); if `quarter == 1`, `now ≥ recorded_kickoff + MIN_QUARTER_SECONDS`, else `now ≥ posted_at[quarter − 2] + MIN_QUARTER_SECONDS` (`QuarterTooSoon`); `home ≥ home_score[quarter − 2]` and `away ≥ away_score[quarter − 2]` when `quarter > 1` (`ScoreDecreased`); `is_final` must be `true` when `quarter == 4` and `false` otherwise, and `had_overtime` needs `is_final` (both `FinalFlagMismatch`; the fourth post is the final score, after any overtime; the keeper waits for the sources to report final). Sets the scores and `posted_at`, increments `quarters_posted`; when `quarter == 4` sets `status = Final` and `final_had_overtime = had_overtime`. Emits `ScoresPosted`.

**`mark_game(new_status)`** — signer: admin. `new_status ∈ {Postponed, Cancelled, Suspended}`; `Scheduled` and `Final` are `InvalidGameStatus`, and a discriminant outside the enum does not deserialise.
Checks: `status == Scheduled` (`GameNotScheduled` for a `Final` record, `GameAlreadyMarked` for one already marked); for `Postponed` and `Cancelled`, `quarters_posted == 0` (`InvalidGameStatus`; a game with scores can only be suspended). Sets status and `marked_at`. Emits `GameMarked`. Irreversible; a game marked in error stays marked and its pools are returned; the corrected game is a new record.

### 4.3 Pool creation and buying

**`create_pool(nonce, token, price, preset, access_type, gate_key, allowlist_root, creator_addon_bps, integrator, integrator_bps, initial_boxes)`** — signer: creator; payer: creator. Accounts: config, game, pool (init), vault (funded for SOL, created and initialised as a token account for SPL), counter (init if needed), the creator's override slot (§3.6, required, read when initialised), the SlotHashes sysvar (required; read when `initial_boxes > 0`), system program; for an SPL token also the rule's mint, the token program, and the creator's token account when `initial_boxes > 0`; and, last, the integrator wallet, writable, exactly when `integrator_bps > 0` (an optional account, absent otherwise).
Checks: `!config.paused`; `game.status == Scheduled`; `now < game.recorded_kickoff`; `tokens[token].enabled`; `price == min_price + k × step` for some integer `k` and `price ≤ max_price`; `preset` is a valid discriminant; `access_type` valid, with `gate_key != default` iff `Link` and `allowlist_root != 0` iff `Allowlist` (`InvalidAccessType` otherwise), and on a `Link` pool `gate_key != program id` (`GateKeyMissing`: Anchor passes an absent optional account as the program id, so a gate key equal to it would read as "no gate key passed" in `buy` — a pool nobody could buy into; 2026-10-23 audit); `creator_addon_bps + integrator_bps ≤ config.addon_budget_bps`; `integrator_bps == 0` iff `integrator == default`, and the integrator account is passed iff `integrator_bps > 0`, is `integrator`, and is not executable (`IntegratorMismatch` for each; the account is writable because `settle` takes it writable, so an integrator no settlement could be built for is refused here and not at the first prize: this program's id is how an absent optional account is passed, so it reads as no account, and a key the runtime will not write-lock — a sysvar, a built-in program — fails Anchor's `mut` constraint, `ConstraintMut`; 2026-11-10 audit); `counter.open_count < limit.max_open_pools`; `initial_boxes ≤ limit.max_own_boxes`.
Effects: computes and stores fee amounts (§5.1); writes every field; `status = Open`; `winning_box = [255; 4]`; increments `counter.open_count`; if `initial_boxes > 0`, runs the `buy` logic (below) for the creator in the same instruction, without the gating step: the creator is setting the gate in this very instruction, and need not be on their own allowlist. Emits `PoolCreated`, then `BoxesBought` if boxes were bought, then `PoolLocked` if those boxes were the 25th.

**`buy(count, allowlist_proof)`** — signer: buyer; payer: buyer. Accounts: config, game, pool, vault, the creator's counter (decremented on lock), the creator's override slot (§3.6, required; read only when the buyer is the creator), the SlotHashes sysvar, system program; for an SPL pool also the pool's mint, the token program and the buyer's token account; plus the optional `gate_key` account, which must be present and signing when `access_type == Link`. `allowlist_proof` is a `Vec<[u8; 32]>`, the §6.4 proof for the buyer when `access_type == Allowlist`, empty otherwise.
Checks: `!config.paused`; `status == Open`; `now < game.recorded_kickoff`; `game.status == Scheduled`; `1 ≤ count ≤ 25 − sold`; if buyer is creator, `creator_boxes + count ≤ limit.max_own_boxes`; gating: on a `Link` pool the `gate_key` account is present, its key equals `pool.gate_key` and it signed (`GateKeyNotSigner` for all three); on an `Allowlist` pool `allowlist_proof` has at most 32 entries and folds from the buyer's leaf to `pool.allowlist_root` per §6.4 (`AllowlistProofInvalid` for both); on a `Public` pool nothing. The gate-key slot is ignored on pools that are not `Link` and the proof is ignored on pools that are not `Allowlist`, so one client code path serves every pool. The creator buying in their own gated pool through `buy` is gated like anyone else.
Effects: transfers `count × price` from buyer to vault; assigns boxes (§6.1); `sold += count`; if buyer is creator, `creator_boxes += count`; if `sold == 25`: `status = Locked`, `locked_at = now`, counter decremented. Emits `BoxesBought { buyer, boxes[], count, sold_after }` and, on lock, `PoolLocked`.

**`sponsor(amount)`** — signer: sponsor; payer: sponsor. Accounts: config, game, pool, vault, sponsorship (init if needed), system program; for an SPL pool also the pool's mint, the token program and the sponsor's token account.
Checks: `!config.paused`; `status ∈ {Open, Locked, Drawn}` (a full pool is usually drawn well before kickoff and can still be sponsored), else `PoolNotOpen`; `now < game.recorded_kickoff`; `game.status == Scheduled`; `amount ≥ price`; `sponsored_total + amount ≤ tokens[token].max_sponsorship` (the cap as configured now, not as it was at creation).
Effects: transfers `amount` to the vault; creates `Sponsorship` (increment `sponsor_count`, `sponsorships_open`) or adds to it; `sponsored_total += amount`. Emits `Sponsored { sponsor, amount, sponsored_total }`.

**`sponsor_box(box_index, amount)`** — signer: sponsor; payer: sponsor. The same accounts as `sponsor`. Checks: every `sponsor` check, then `box_index < 25` and bit `box_index` of `pool.sponsored_boxes` clear, else `BoxAlreadySponsored` (one sponsor per box; the box need not be sold). Effects: every `sponsor` effect, then sets bit `box_index` in `pool.sponsored_boxes` and in `sponsorship.boxes`. Emits `BoxSponsored { sponsor, box_index, amount, sponsored_total }` instead of `Sponsored`. The box's owner is untouched and takes its prizes as before; a `Sponsorship` can hold marks on several boxes through several calls, and the marks are never cleared (a returned pool returns the money, §4.6, and closes the account). Added 2026-10-21.

**`rotate_gate_key(new_key)`** — signer: creator (`Unauthorized` otherwise). Checks `access_type == Link` (`InvalidAccessType`), `new_key != default` and `new_key != program id` (`GateKeyMissing`, as at creation). Emits `GateKeyRotated` (the new key is public information; only signatures from it matter).

A wrong or missing client-side account — an SPL pool without its mint, token account or token program, a token account of another mint, a token program other than the pool's, a pool, vault or counter at a non-canonical address — fails with Anchor's own constraint errors (`ConstraintAccountIsNone`, `ConstraintTokenMint`, `RequireKeysEqViolated`, `ConstraintSeeds`, `ConstraintHasOne`, `InvalidProgramId`), not with a §8 code.

### 4.4 Draw

What Entropy is (read from `regolith-labs/entropy` at `f26ae03`, the commit `verify.osec.io` reports for Regolith's deployment `3jSkUuYBoJzQPMEzTvkDFXCZUBksPamrVhrnHR9igu2X`, and confirmed against that bytecode on 2026-10-07), and which deployment this program uses: the platform's own, a fork of that commit with `Open` re-enabled, the program id changed, the `security.txt` contact changed, and `Sample` failing where Regolith's writes a fallback (below; from Step 8b), nothing else (ARCHITECTURE › Randomness). `ENTROPY_PROGRAM` names it from Step 5b; the Step 5 instructions below were built and tested against Regolith's bytecode, which is identical in everything they touch except that fallback.

- `Var` account, 240 bytes: an 8-byte steel discriminator (`EntropyAccount::Var = 0`, so all zero), then the `#[repr(C)]` struct, in order and naturally aligned: `authority: Pubkey` (offset 8), `id: u64` (40), `provider: Pubkey` (48), `commit: [u8;32]` (80), `seed: [u8;32]` (112), `slot_hash: [u8;32]` (144), `value: [u8;32]` (176), `samples: u64` (208), `is_auto: u64` (216), `start_at: u64` (224), `end_at: u64` (232). PDA seeds `["var", authority, id.to_le_bytes()]`. There is no field recording when or by whom it was sampled. The program declares this layout and the `Sample` instruction data in its own module rather than depending on the `entropy-api` crate (which is on an older `solana-program` major than Anchor 1.2); a test decodes a `Var` fetched from mainnet (ORE's `BWCaDY96Xe4WkFq1M7UiCCRcChsJ3p51L5KrGzhxgm2E`) against the declaration.
- `Open(id, commit, is_auto, samples, end_at)`, discriminator 0, data `[0] ‖ id u64 ‖ commit [u8; 32] ‖ is_auto u64 ‖ samples u64 ‖ end_at u64` (65 bytes; `is_auto` is eight bytes — `api/src/instruction.rs` declares `is_auto: [u8; 8]` and the SDK writes `(is_auto as u64).to_le_bytes()` — found in Step 5b when the fork's bytecode first parsed an `Open`), accounts `[authority (w, s), payer (w, s), provider (w), var PDA (w), system]`: the provider is **not** required to sign (the check is commented out in Regolith's source and the fork leaves it so), so the Entropy program does not prove the commit came from the provider; `set_var`'s provider check is a label, and the commit binding below is what makes a self-made commit worthless. `end_at` must be in the future. Disabled in Regolith's deployment (the dispatcher arm is commented out; it fails with `InvalidInstructionData`); enabled in the platform's.
- `Sample`, discriminator 5, accounts `[signer (s), var (w), SlotHashes]`: any signer, once `Clock.slot ≥ end_at`; silent no-op if already sampled. Reads the `SlotHashes` sysvar for `end_at`. A bank's sysvar holds the hashes of the slots before it, so the entry for `end_at` is first present in slot `end_at + 1`, and is gone once 512 newer entries exist (about 100 seconds at the 200 ms slot time mainnet runs from epoch 1052; windows here are counted in slots, not seconds); if slot `end_at` was skipped there is never an entry. **Where the lookup misses, Regolith's program records `keccak(end_at.to_le_bytes())` instead** — a value anyone could compute at `Open` — and a `Var` sampled that way is not random and must never be drawn on. **The platform's deployment fails instead** (`SlotHashUnavailable`, Entropy error `2`; from Step 8b) and writes nothing, so a too-early, too-late or skipped-slot `Sample` leaves the `Var` unsampled and the next attempt, or a replacement, is still possible; before that change a `Sample` landing in slot `end_at` itself poisoned the `Var` for good, which anyone could arrange for a transaction fee. This program's `sample_var` and `draw` still refuse the fallback value (below): the refusal costs nothing and proves the hash against the sysvar rather than trusting any deployment's code. About 127k compute units on the deployed bytecode (it decodes the whole sysvar).
- `Reveal(seed)`, discriminator 4, accounts `[signer (s), var (w)]`: any signer, once `Clock.slot ≥ end_at` and `slot_hash != 0`; silent no-op if the seed is already set; requires `keccak(seed) == commit` (else `InvalidInstructionData`); sets `value = keccak(slot_hash ‖ seed ‖ samples.to_le_bytes())`.
- `Next(end_at)`, discriminator 2: authority only; rolls `commit = seed` and clears the rest for the next value. `Close`, discriminator 1, accounts `[signer (w, s), var (w), system]` — three accounts, the processor's `let [signer_info, var_info, system_program] = accounts`, not the two Regolith's `sdk::close` builds: authority only, returns the rent.

Entropy flow, in order: the keeper, acting as the provider named in `config.entropy_provider`, generates a 32-byte seed and stores it durably before anything is sent; opens a `Var` on `ENTROPY_PROGRAM` (authority = provider = keeper, `commit = keccak(seed)`, `samples = 1`, `is_auto = 0`, `end_at` ≈ 150 slots ahead); calls `set_var`, which records the `Var`, its `end_at` and its `commit` on the pool; from `end_at + 1` someone — the keeper first, anyone else if it is late — calls `sample_var` (this program CPIs `Sample` and verifies the hash); the keeper calls Entropy `Reveal(seed)` directly; the keeper calls `draw`; then closes the `Var` through Entropy to recover its rent. `sample_var` and Entropy's `Sample` and `Reveal` are permissionless, so the SDK exposes all three and the public verify page offers them: if the keeper is down, anyone can keep a pool's draw honest by sampling in the window (a reveal needs the seed, which only the keeper has, so a reveal from elsewhere happens only if the keeper has published the seed by other means).

**`set_var(var)`** — signer: keeper. Accounts: config, the pool's `GameRecord` (`has_one`), pool, `var`.
Checks: `status == Locked` (`PoolNotLocked`); `pool.var == default` (`VarAlreadySet`); `now < min(game.scheduled_kickoff, game.recorded_kickoff)` (`VarAfterKickoff`: the commit a draw is checked against must be on the pool before the game has a shape; the grace `draw` has past kickoff (below) is for finishing a draw already bound, never for starting one — 2026-11-02); `var` is owned by `ENTROPY_PROGRAM`, 240 bytes long with a zero discriminator (`VarNotEntropy`); `var.provider == config.entropy_provider` (else `VarProviderMismatch`; a label the opener sets, not a proof — it keeps the verify page honest and tells an auditor which key holds the seed, while the commit binding and the rules in ARCHITECTURE › Randomness are what make a self-made commit useless); `var.commit != 0`; `var.seed == 0`, `var.slot_hash == 0`, `var.value == 0` (committed, unsampled, unrevealed); `var.samples == 1`; `var.is_auto == 0`; `Clock.slot < var.end_at ≤ Clock.slot + VAR_END_AT_MAX_LEAD` (each `VarNotFresh`; the upper side from the 2026-10-23 audit and `set_var` only, so a keeper-bound end slot is always within reach of the window rules below). Sets `pool.var`, `var_end_at = var.end_at`, and (Step 5b) `var_commit = var.commit`. Emits `VarSet`. One call per pool; the admin's `replace_var` is the only way to change it.

**`sample_var()`** — signer: anyone (the CPI's signer and nothing else; no `config` account). Accounts: pool, the recorded `var`, `SlotHashes` sysvar, Entropy program (`address = ENTROPY_PROGRAM`, a constant, never a caller-supplied key).
Checks: `status == Locked`; `pool.var != default` (`VarNotSet`); `var == pool.var` (`VarMismatch`); `sampled_slot == 0` (`VarAlreadySampled`); `var.end_at == pool.var_end_at` (`VarEndAtMismatch`; the `Var`'s authority is the keeper, and Entropy lets an authority `Close` a `Var` and `Open` the same address again with the same commit and a later end slot — after seeing the first slot's hash. The pool's recorded end slot is the one the draw is bound to; a `Var` carrying any other is refused before the CPI and again after it, and at `draw`. 2026-10-23 audit, the Blocker); `Clock.slot ≥ pool.var_end_at` (`SampleTooEarly`). If `var.slot_hash == 0`, CPIs Entropy `Sample` — which on the platform's deployment fails with Entropy's `SlotHashUnavailable` (`2`) when the sysvar has no entry for `end_at`, and that failure is the transaction's error: a `sample_var` in slot `end_at` itself, or after the window, or on a skipped `end_at`, fails there with the `Var` untouched — then re-reads the `Var` from the account's live buffer — with Anchor's typed accounts this is `reload()`; with an `UncheckedAccount` and the program's own decoder it is a second decode. Either way the copy from before the CPI is never reused: without the re-read the program would see a zero `slot_hash` and fail the check below against stale data (OtterSec's `missing_account_reload` lint catches exactly this; the Step 5 suite has a test for it). Then, whether this call sampled or someone else did, reads `SlotHashes` itself and requires that it still contains `pool.var_end_at` and that `var.slot_hash` equals that entry (else `SampleWindowMissed`); this is what proves the recorded hash is the real slot hash and not the `keccak(end_at)` fallback, whatever deployment wrote it. Sets `sampled_slot = Clock.slot`, `sampled_hash = var.slot_hash`. Emits `VarSampled`. Permissionless because the sampling window is the one place a single absent party could otherwise decide a draw's fate: with anyone able to sample, neither a keeper outage nor a keeper that would rather miss the window can leave a pool unsampled while the verify page is open.

**`draw()`** — signer: keeper. Accounts: the pool's `GameRecord` (`has_one`), pool, the recorded `var`.
Checks: `status == Locked`; `!drawn` (`AlreadyDrawn`); `game.status == Scheduled` (`GameNotScheduled`: a marked game's pools are returned or split, never drawn); `now < min(game.scheduled_kickoff, game.recorded_kickoff) + DRAW_GRACE` (`DrawAfterKickoff`: the draw window closes ten minutes after kickoff whatever is posted; the earlier of the two kickoffs so that a keeper-pushed `recorded_kickoff` cannot reopen it. The 2026-10-24 audit closed the window at kickoff itself, since from then on the game has a shape — a score, even an unposted one — that the seed holder could read before choosing which pools to give axes; the grace (2026-11-02) exists because a pool that fills in the last seconds before kickoff is otherwise returned for want of time alone, while the first quarter cannot be posted for `MIN_QUARTER_SECONDS` and the `Var` the draw is bound to — its commit, its end slot — was fixed by `set_var` before kickoff, so the ten minutes give the seed holder nothing to choose: the value is already determined, and a pool with no `Var` bound before kickoff cannot be drawn at all. A pool still `Locked` when the window closes is returned by `return_boxes`); `game.quarters_posted == 0` (`DrawAfterScores`: once a quarter's scores are on the record every winning box is a function of the axes alone, so a draw after the first post would be a choice of winner; defence in depth behind the deadline, and the reason the grace is shorter than `MIN_QUARTER_SECONDS` — 2026-10-23 audit); `pool.var != default` (`VarNotSet`); `var == pool.var` (`VarMismatch`); `sampled_slot != 0` (`VarNotSampledHere`); `var.slot_hash == pool.sampled_hash` (the `Var` has not been rolled with `Next` or re-opened; `VarNotSampledHere`); `var.end_at == pool.var_end_at` (`VarEndAtMismatch`, the same binding as `sample_var`); `var.slot_hash != keccak(var.end_at.to_le_bytes())` (defence in depth against the fallback, `VarFallbackHash`); `var.seed != 0` and `var.value != 0` (revealed, `VarNotRevealed`); (Step 5b) `keccak(var.seed) == pool.var_commit` (`VarCommitMismatch`) and `var.samples == 1` (`VarNotFresh`); `var.value == keccak(var.slot_hash ‖ var.seed ‖ var.samples.to_le_bytes())` (recomputed, `VarNotRevealed` if not).
Effects: derives both axes (§6.2) from `var.value`; `drawn = true`; `status = Drawn`. Emits `DigitsDrawn { home_axis, away_axis, var, value }`. A `Var` closed through Entropy is a system-owned, empty account, so a `draw` naming it fails the owner constraint (`VarNotEntropy`) before any status check — the expected error after `Close`, not `PoolNotLocked`.
Why the two Step 5b checks: with them, `value` is determined by the commit this program recorded before the end slot, the slot hash this program verified against `SlotHashes`, and a seed whose keccak is that commit — three things the Entropy program has no say in. The draw's outcome therefore does not depend on the Entropy deployment behaving, which is what lets the platform operate that deployment (and hold its upgrade authority) without the draw's fairness resting on it.

**`replace_var(new_var)`** — signer: admin. Accounts: config, the pool's `GameRecord` (`has_one`), pool, `new_var`, `SlotHashes` sysvar.
Checks: `status == Locked`; `!drawn`; `now < min(game.scheduled_kickoff, game.recorded_kickoff)` (`VarAfterKickoff`: a replacement after kickoff would be a fresh commit chosen with the game under way; the admin's remaining move on a pool whose window was missed at the last minute is to let `return_boxes` return it — 2026-11-02); `pool.var != default` (`VarNotSet`: the admin replaces a `Var`, never binds the first one — a pool with no `Var` has no window to miss, and the first binding is the keeper's; Step 5 shipped without this check, Step 5b adds it); `var_replacements < 2` (else `TooManyVarReplacements`); `sampled_slot == 0` (else `VarAlreadySampled`: a `Var` with a verified sample is never abandoned — its value is fixed and only the reveal is outstanding, which the provider can always do; the only reason left to replace is a missed window); the window is gone: `Clock.slot > pool.var_end_at` and `SlotHashes` holds no entry for `pool.var_end_at` — aged out of the 512-slot window, or a skipped slot that was never produced (else `SampleWindowOpen`: while the entry is there anyone can still `sample_var`, and a replacement then would be a choice between two outcomes; 2026-10-23 audit); `new_var != pool.var` (`VarAlreadySet`); `new_var` passes every `set_var` check from the layout check onward except the `VAR_END_AT_MAX_LEAD` lead (the replacement is opened for a multisig that needs hours to execute; the admin chooses it and can always `cancel_pool` instead). Sets `pool.var = new_var`, `var_end_at`, (Step 5b) `var_commit`, `var_replacements += 1`; `sampled_slot` and `sampled_hash` are already zero. Emits `VarReplaced { old, new }`. Never callable by the keeper. Why a cap: a `Var` only ever needs replacing when the sample window was missed; a third miss is an incident, not bad luck, and the admin's remaining move is `cancel_pool` (full return). Without a cap, a party who knew a seed and could delay sampling could re-roll until a value suited them; with it, that party gets at most three tries, every try is an event on a public verify page, and since anyone can sample in the window, delaying the sample is not in any one party's gift. What the cap does not remove: a keeper that deliberately lets a window pass (no `sample_var` from anyone for 512 slots, about three and a half minutes) and an admin that then replaces have, together, a best-of-three over the draw. Both are platform keys; the trade is disclosed in ARCHITECTURE › Randomness, and every replacement is a `VarReplaced` event and a count on the pool that the verify page shows. Why no replacement after a sample: once the slot hash is on the `Var` the value is decided, and a provider who could swap the `Var` at that point could choose between outcomes; refusing it leaves a provider who dislikes the value exactly one move, `cancel_pool` and a full return, which gains nothing.

### 4.5 Settlement

**`settle(quarter)`** — signer: keeper. `quarter` 1–4. Accounts: config, game, pool, vault, winner wallet (and ATA for SPL), `fee_wallet` (and ATA), creator (and ATA), integrator (and ATA) when set, token program, associated-token program, and on SPL pools the Memo program (§5.4), system program. The keeper is the payer for any ATA creation.
Checks: `status == Drawn`; `game.status != Suspended` (`GameSuspended`: once the admin suspends the game its unpaid quarters are split, never settled, however many are posted — otherwise the keeper could choose settle-then-split or split alone per pool; 2026-10-24 audit); `quarter == quarters_settled + 1`; `game.quarters_posted ≥ quarter`; the passed winner account equals `owners[winning box]` (§6.3), so the winner is computed in the program and the passed account is only verified against it; the fee, creator and integrator accounts match the pool and config.
Effects, in one transaction:
1. If `quarters_settled == 0`: `prize_pool = 25 × price − platform_fee − creator_fee − integrator_fee + sponsored_total`; `quarter_prize[q] = floor(prize_pool × split[q] / 100)` for all four; `unpaid_prize_pool = prize_pool`.
2. `winning_box[quarter − 1] = box`.
3. If `quarter_prize[quarter − 1] > 0`: transfer it to the winner; `unpaid_prize_pool −= it`. If additionally `!fees_paid`: transfer `platform_fee` to `fee_wallet`, `creator_fee` to `creator`, `integrator_fee` to `integrator` (skipped when zero), and set `fees_paid = true`. On a SOL pool, when that credit would leave the integrator's account below the rent-exempt minimum for its data length, `integrator_fee` is transferred to `fee_wallet` instead, in the same instruction: the runtime refuses such a credit and the whole transaction with it, and the integrator is an address the pool's creator chose, so an empty one with a small fee would otherwise hold the prize and every later quarter until its owner cared to fund it (2026-11-10 audit). The pool's stored fees do not change, and no other transfer is redirected (§5.4).
4. `quarters_settled += 1`; if it reaches 4, `status = Settled`.
Emits `QuarterSettled { quarter, home, away, box, winner, amount, fees_paid_now: bool, platform_fee, creator_fee, integrator_fee }` (the `box` field is `box_index` in the Rust struct and the IDL, since `box` is a Rust keyword and Anchor would carry the raw identifier `r#box` into the IDL; §7), the three fee fields being the amounts moved in this call and to whom (the pool's stored fees when `fees_paid_now`, zero otherwise; an integrator fee that went to `fee_wallet` is reported in `platform_fee`, with `integrator_fee` 0; the stored amounts themselves are in `PoolCreated`). A zero-share quarter (Q1–Q3 on `FinalOnly`) still records the winning box and emits the event with `amount = 0`; it moves no funds and does not pay fees.

Idempotency: a repeated `settle` for the same quarter fails on the ordering check, so the keeper can retry blindly after a timeout.

**`close_pool()`** — permissionless; the caller signs only as the payer for a missing destination token account. Accounts: payer, config, pool, vault, `fee_wallet` and creator (both always passed so the account list is static; the destination is one of them), and for SPL pools the mint, the destination's associated token account, the token program, the associated-token program and the Memo program (§5.4); system program. Neither `game` nor the counter is read (`close_counter` is its own instruction).
Checks: `status ∈ {Settled, Returned, Split}` (`PoolNotTerminal`); `sponsorships_open == 0` (`SponsorshipsStillOpen`); if `Returned` or `Split`, every sold box has its `returned` bit set (`BoxesStillOutstanding`); `fee_wallet == config.fee_wallet` and `creator == pool.creator` (`FeeAccountMismatch`). Effects: transfers the vault's remaining balance (dust, and for SOL the vault's rent) and the pool account's rent to the destination: `creator` if `abandoned`, else `fee_wallet`. Closes the vault (SPL: `close_account` after the token balance is swept to the destination's associated token account, created idempotently if missing) and the pool. Emits `PoolClosed { destination, dust }`, where `dust` is the token amount swept: the vault's token balance for SPL; for SOL, the vault's lamports above its own rent-exempt minimum (that minimum, and the pool's rent, go to the same destination but are rent, not dust). The SOL figure is a saturating subtraction: a vault funded under one rent schedule and closed under a higher one holds less than the new minimum, and the pool still closes and reports `dust = 0` rather than failing on an underflow (2026-10-23 audit; the closing transfer itself moves whatever is there).

**`close_counter()`** — permissionless (no signer). Accounts: counter, config (`has_one = fee_wallet`), `fee_wallet`. Checks `open_count == 0` (`CounterNotEmpty`). Rent to `fee_wallet`. No event. Built in Step 4, because that step's acceptance needs the counter to close at zero.

### 4.6 Returns, splits, cancellation, reclaim

Returns are executed per owner set so a full pool fits in a few transactions: a SOL batch of 24 owners with the counter is 1,247 bytes, over the 1,232-byte packet, so the keeper pages SOL returns at twelve owners (851 and 819 bytes for a full pool); an SPL batch is capped at eight owners when their token accounts must be created (each create and transfer is seven inner instructions, and the transaction's compute-budget instruction is one more, against the runtime's trace limit of 64; nine fit when the instruction stands alone, which is what the Mollusk bench row measures) and at about eleven by size when they exist. The program accepts any batch length. All of them are idempotent through the `returned` bitmap: a box is paid at most once in a pool's life, whichever of `return_boxes`, `split` or `reclaim` pays it, and nothing but a status change or a box paid counts as progress.

Owner batches, shared by `return_boxes` and `split`: the remaining accounts are the owner wallets, each followed by its associated token account for the pool's mint on an SPL pool (`[owner, ata]*`; `[owner]*` on SOL). The list is the keeper's choice of **which** owners to pay in this call, never of how much or to where: for every passed wallet the program collects the boxes `b` with `owners[b]` equal to it and bit `b` clear, pays one transfer for their sum to that wallet (or to the ATA it derived for that wallet, created idempotently with the keeper as payer when funds move to it), sets the bits and emits one event, boxes in ascending index order. The default pubkey — the marker for an unsold box in `owners` — is never an owner: a batch entry carrying it collects nothing, so unsold boxes cannot be paid to anyone (from Step 8b; before it the SOL path failed in the runtime and the SPL path would have paid a token account nobody can sign for). A passed wallet that owns no unreturned box moves nothing and emits nothing, so a duplicate or a stranger in the list is harmless; a call that neither changes the pool's status nor pays a box fails with `NothingToReturn`, which is what a blind retry of a finished batch sees. A token account that is not the derived ATA, an SPL list with an odd number of entries, or a missing mint or token program fail with Anchor's own errors (`RequireKeysEqViolated`, `AccountNotEnoughKeys`, `ConstraintAccountIsNone`), as in §4.3. Nothing is created for a transfer that does not happen.

The counter: `return_boxes`, `cancel_pool`, `reclaim` and `reclaim_sponsorship` take the creator's `CreatorCounter` (§3.5) as an optional account. It is required (`ConstraintAccountIsNone` when absent) and decremented on the one call that moves the pool out of `Open`, and is not read otherwise.

**`return_boxes()`** — signer: keeper (payer for ATA creation). Accounts: config, game, pool, vault, counter (optional, above), and for SPL pools the mint, the token program, the associated-token program and the Memo program (§5.4); system program. Remaining accounts: the owner batch.
Precondition, one of (else `NotReturnable`; a `Settled` or `Split` pool satisfies none, and the program refuses both before looking):
- unfilled: `status == Open` and `now ≥ game.recorded_kickoff`;
- undrawn: `status == Locked`, `!drawn` and the draw window is closed — at `min(game.scheduled_kickoff, game.recorded_kickoff)` when `pool.var == default` (nothing was bound before kickoff, and `set_var` refuses from then on, so no draw can follow), else at that kickoff `+ DRAW_GRACE`, the instant `draw` stops accepting (§4.4). A filled pool that never got axes is returned by the keeper without waiting for the admin, and never while a draw could still land (2026-10-24 audit; the grace 2026-11-02);
- marked: `game.status ∈ {Postponed, Cancelled}` and `!fees_paid`;
- suspended before any payout: `game.status == Suspended` and `!fees_paid` (a `FinalOnly` pool whose first three settlements moved nothing is still before any payout);
- cancelled: `cancelled_by_admin`;
- already returning: `status == Returned` and `!fees_paid` (continuation calls, including after a `reclaim` or `reclaim_sponsorship` moved the pool there).
Effects: on the first call (`status != Returned`): if `status == Open` decrement the counter; set `status = Returned`. Then for every box `b` with `owners[b]` in the passed set and bit `b` clear: transfer `price`, set bit `b`. One transfer per owner (sum of their boxes). Emits `BoxesReturned { owner, boxes[], amount }` per owner paid. An unfilled pool with no box sold becomes `Returned` with an empty batch.

**`return_sponsorship()`** — signer: keeper (payer for ATA creation). Accounts: config, pool, vault, sponsorship, `sponsorship.wallet` (and its ATA, the token program, the associated-token program and the Memo program for SPL); system program. No `game`.
Checks, in order: `!fees_paid` (`FeesAlreadyPaid`: the sponsorship is committed, §5.3); `status == Returned` (`NotReturnable`); the destination account equals `sponsorship.wallet` (an `address` constraint, so a substituted account is Anchor's `ConstraintAddress`). Effects: transfer `amount`; close the `Sponsorship` with rent to the wallet; `sponsorships_open −= 1`. `sponsored_total` and `sponsor_count` are not changed. Emits `SponsorshipReturned`.

**`cancel_pool()`** — signer: admin. Accounts: config, pool, counter (optional). No `game`, no vault. Checks, in order: `status ∈ {Open, Locked, Drawn}` (`NotReturnable`); `!fees_paid` (`FeesAlreadyPaid`: after the first prize only the game-level suspended path applies). Effects: `cancelled_by_admin = true`; if `Open`, decrement counter; `status = Returned`. Emits `PoolCancelled`. The keeper then runs `return_boxes` and `return_sponsorship`.

**`split()`** — signer: keeper (payer for ATA creation). Accounts: config, game, pool, vault, and for SPL pools the mint, the token program, the associated-token program and the Memo program (§5.4); system program. Remaining accounts: the owner batch.
Checks, in order: `game.status == Suspended` or `pool.status == Split` (`NotSuspended`: a pool that `reclaim` moved into `Split` after a payout is already dividing what is left, and the keeper finishes the batches whatever the game's status became since — a `Final` game cannot settle a `Split` pool, so without this the remaining owners would have had to reclaim one by one; 2026-10-23 audit); `fees_paid` (`NotSplittable`: before the first payout the pool is returned in full by `return_boxes`); `status ∈ {Drawn, Split}` (`NotSplittable`). Effects: on the first call (`status == Drawn`), `split_amount = floor(unpaid_prize_pool / 25)`, `status = Split`. For each unreturned box owned by a passed owner: transfer `split_amount`, set the bit, `unpaid_prize_pool −= split_amount`. Emits `BoxesSplit { owner, boxes[], amount }` per owner paid. Sponsorships are inside `unpaid_prize_pool` and go with it; `return_sponsorship` fails because `fees_paid`, and `close_sponsorship` closes the account. What the division leaves (`unpaid_prize_pool` at the first call minus `25 × split_amount`, at most 24 base units) stays in `unpaid_prize_pool` and in the vault, and is the dust `close_pool` sweeps. The program does not require every posted quarter to be settled before the split, and from the 2026-10-24 audit `settle` refuses a suspended game outright (§4.5), so a quarter posted but not yet settled when the admin marks the game is split with the rest: what is paid at the mark is paid, what is not is divided. A working keeper settles a posted quarter within minutes, and the admin marks a game suspended once the league's word is in, which is never that quick; the ordering is the admin's to respect, not the program's to enforce.

**`reclaim()`** — signer: the box owner (payer for their own missing ATA). Accounts: game (`has_one` on the pool), pool, vault, counter (optional), and for SPL pools the mint, the signer's ATA, the token program, the associated-token program and the Memo program (§5.4); system program. No `config`.
Checks, in order: `status != Settled` (`NotReturnable`); `now ≥ game.scheduled_kickoff + RECLAIM_DELAY` (`ReclaimTooEarly`; the scheduled kickoff, never `recorded_kickoff`); the signer owns at least one box (`NotOwner`) and at least one of them is unreturned (`NothingToReturn`, so a second reclaim fails). (A pool already in `Returned` or `Split` whose keeper never finished the batches is covered too: after 30 days the owner takes what the pool already owes them, at the amount the pool already fixed, and the pool is not marked abandoned.)
Effects: if `status ∈ {Open, Locked, Drawn}` (the pool was never resolved): `abandoned = true`; if `status == Open` decrement the counter; if `!fees_paid`, `status = Returned`, else `status = Split` and `split_amount = floor(unpaid_prize_pool / 25)`. Then for every unreturned box the signer owns: transfer `price` (if `!fees_paid`) or `split_amount` (and `unpaid_prize_pool −= split_amount`), set the bit; one transfer for the sum. Emits `BoxesReclaimed`.

**`reclaim_sponsorship()`** — signer: the sponsor (payer for their own missing ATA; the `Sponsorship` is at `["sponsorship", pool, signer]`, so a wallet that never sponsored has no account to pass). Accounts: game, pool, vault, sponsorship, counter (optional), SPL accounts as for `reclaim`; system program. No `config`. Checks, in order: `!fees_paid` (`FeesAlreadyPaid`); `now ≥ scheduled_kickoff + RECLAIM_DELAY` (`ReclaimTooEarly`); `status != Settled` (`NotReturnable`). Effects: as the unresolved-pool step above if needed (`abandoned`, the counter, `status = Returned`); transfer `amount` to `sponsorship.wallet`; close the account to the wallet; `sponsorships_open −= 1`. Emits `SponsorshipReturned`.

**`close_sponsorship()`** — permissionless (no signer). Accounts: pool, sponsorship, `sponsorship.wallet` (`address`-constrained). Checks: `status ∈ {Settled, Split}` (`PoolNotTerminal`: the sponsorship is committed and the pool is terminal; on a `Returned` pool the sponsorship is paid back by `return_sponsorship` or `reclaim_sponsorship`, never closed empty-handed). Closes the account with rent to `sponsorship.wallet`; `sponsorships_open −= 1`. Emits `SponsorshipClosed { sponsor, amount }` with the amount that stays committed.

None of the seven consults `paused` (ARCHITECTURE › Trust model: pausing can never trap funds). Every wallet that receives funds here was verified by the program in the same instruction: a box owner against `owners`, a sponsor against its own `Sponsorship` account; the keeper and the reclaiming party choose which, never where.

## 5. Money

### 5.1 Fee amounts, fixed at creation

```
P              = 25 × price
platform_fee   = floor(P × config.platform_bps / 10_000)
creator_fee    = floor(P × (config.creator_bps + creator_addon_bps) / 10_000)
integrator_fee = floor(P × integrator_bps / 10_000)      // 0 when unset
```

Stored on the pool; config changes later never touch them.

### 5.2 Prizes, fixed at the first settlement

```
prize_pool       = P − platform_fee − creator_fee − integrator_fee + sponsored_total
quarter_prize[q] = floor(prize_pool × split[q] / 100)
dust             = prize_pool − Σ quarter_prize      // ≤ 3 base units on any preset
```

`sponsored_total` cannot change after kickoff (`sponsor` requires `now < recorded_kickoff`) and the first settlement cannot happen before kickoff + 15 minutes, so computing prizes at the first settlement is well defined.

### 5.3 Where money goes, by outcome

| Outcome | Buyers | Sponsors | Platform | Creator | Integrator |
|---|---|---|---|---|---|
| Settled | Prizes to winners | In the prizes | `platform_fee` + dust + pool/vault rent at close | `creator_fee` | `integrator_fee` (to the platform if the integrator's account could not receive it, §4.5) |
| Returned before any payout | `price` per box | Full amount + account rent | Pool/vault rent at close; counter rent | Nothing | Nothing |
| Suspended after a payout (Split) | Paid prizes stay; `unpaid_prize_pool / 25` per box | Committed (inside the split) | Fees already taken + dust + rent | Fee already taken | Fee already taken |
| Abandoned, never paid | `price` per box via `reclaim` | Full amount via `reclaim_sponsorship` | Counter rent only | Pool/vault rent + dust at close | Nothing |
| Abandoned, partly paid | `unpaid_prize_pool / 25` via `reclaim` | Committed | Fees already taken; counter rent | Fee already taken; pool/vault rent + dust | Fee already taken |

Worked numbers (SOL, 0.05 per box, 2% creator add-on, `Standard`): `P` 1.25; fees 0.0625 / 0.0875 / 0; prize pool 1.1; quarters 0.22 / 0.22 / 0.22 / 0.44; vault 1.25 → 0.88 after Q1. With a 1 SOL sponsorship: prize pool 2.1; quarters 0.42 / 0.42 / 0.42 / 0.84; vault 2.25 → 1.68 after Q1. Smallest possible quarter prize: 0.05 SOL boxes, 15% total fee, 20% share = 0.2125 SOL.

### 5.4 Token transfers

- SOL: `system_program::transfer` from the vault PDA (signed with vault seeds) to the recipient wallet. Recipient accounts are plain system accounts; no ATA logic. The runtime refuses a transaction that leaves any account with lamports but fewer than the rent-exempt minimum for its size (890,880 lamports for an account with no data at the default rate of 6,960 per byte; 650,240 at mainnet's 5,080), so a payout smaller than that to a wallet holding nothing would fail. On the launch ladder (0.05 SOL a box) no prize, return, split share or creator fee comes near it: the smallest are a split share of 10,625,000 lamports (an `Even` pool at the 15% maximum fee, suspended after Q3) and a creator fee of 62,500,000. The integrator fee is the one amount a pool's creator sets, down to 125,000 lamports at 1 bps, to an address the creator names, which is why `settle` alone carries a redirect (§4.5). A SOL ladder whose `min_price` put a prize or a split share under the minimum would need the same care; the admin keeps it well above.
- SPL: `transfer_checked` from the vault token account (authority = pool PDA, signed with pool seeds) to the recipient's associated token account for the pool's mint, created idempotently in the same instruction when missing, with the transaction payer covering its rent. Token-2022 mints are handled through the same interface; the program never assumes the legacy Token program. Seven Token-2022 extensions are not supported, and `initialize` and `update_config` reject a `TokenRule` whose mint carries any of them, whatever its current value (`UnsupportedMintExtension`): `TransferFeeConfig` and `TransferHook` (the amount that arrives is not the amount the program accounts for), `PermanentDelegate` (the delegate can move funds out of the vault without the pool's signature), `NonTransferable` (the vault fills and can never pay out), `DefaultAccountState` (a winner's freshly created account can be born frozen and the prize stuck until the freeze authority acts), `Pausable` (a paused mint fails every transfer) and `ConfidentialTransferMint` (under it a holder can configure their own token account to refuse non-confidential credits, which every payout is, and nothing passed with the transfer can override that as a memo can). Every other extension is accepted; the first two were refused from Step 2, the next four from Step 8b, the seventh from the 2026-11-10 audit.
- Memo on demand (2026-10-23 audit): Token-2022's `MemoTransfer` extension is set by the *account's* owner, not the mint, so no mint check can rule it out; an account that has it refuses any incoming transfer unless the instruction just before the transfer, at the same call depth, is a Memo. Before every SPL payout the program reads the destination token account and, when `MemoTransfer.require_incoming_transfer_memos` is set, CPIs the Memo program (`MEMO_PROGRAM`) with the fixed text `MyBarPool` and no signers, then the transfer. The seven paying instructions (`settle`, `close_pool`, `return_boxes`, `return_sponsorship`, `split`, `reclaim`, `reclaim_sponsorship`) therefore take the Memo program as an account, required on SPL pools (`address`-constrained and `executable`), passed as `None` on SOL pools; an SPL payout without it fails with Anchor's `ConstraintAccountIsNone`. A legacy-Token account has no extensions and never takes the memo path. Without this, a winner who had enabled required memos on their token account would have blocked `settle` for the whole pool — a quarter cannot be skipped — and with it every later quarter.
- Reassigned destination (2026-10-24 audit): on the legacy Token program an associated token account carries no `ImmutableOwner`, so its owner can `SetAuthority(AccountOwner)` and hand it to another key. The associated-token program's idempotent create then fails (`InvalidOwner`), and had the program always called it, one payee could have held every payout of the pool for as long as they liked. The program therefore reads the destination first and skips the create when the account is already an initialised token account for the pool's mint under the pool's token program, whoever its owner is now; the transfer still goes to the derived address. The payee has paid whoever they gave the account to, and nobody else is held. Token-2022 ATAs refuse the reassignment in the first place. A side effect worth knowing: a payout to an existing account no longer spends the no-op create's compute (a settlement with every account present is about 42k CU instead of 79k; an eleven-owner return about 122k instead of 254k).
- Frozen destination: a token account's owner cannot freeze it, only the mint's freeze authority can, and a frozen account fails the transfer. A mint with a freeze authority is accepted by `check_mint` (many mints keep one, and refusing them would refuse most of the tokens worth listing), so this is a config-time judgement — the admin lists a token whose freeze authority they trust not to act against a pool's participants — and, should it happen, the pool follows the abandoned path: the quarter cannot settle, `RECLAIM_DELAY` passes, and every other owner reclaims. Documented, not enforced.

## 6. Algorithms

Reference implementations live in `packages/shared` and are cross-tested against the program with shared vector files. `sha256` is the Solana `hashv` syscall.

### 6.1 Box assignment

Inputs: `slothash` = the 32-byte hash of the newest entry in the `SlotHashes` sysvar at execution (on mainnet that is the previous produced slot's hash, since a bank's sysvar holds the hashes of the slots before it; Surfpool's sysvar also carries the current slot, which is what the Step 4 measurement saw); a client reproducing a purchase reads the sysvar's newest entry as of the transaction's slot, or simply decodes `BoxesBought`, which carries the boxes; `buyer` (32 bytes); `sold` (u8, before this purchase); `count` (u8).

```
seed      = sha256(slothash || buyer || [sold] || [count])
remaining = [b for b in 0..25 if owners[b] == default]    // ascending
for k in 0..count:
    r   = sha256(seed || [k])
    idx = u64_le(r[0..8]) mod len(remaining)
    box = remaining.remove(idx)                              // removes and shifts
    owners[box] = buyer
```

Deterministic given the inputs; `packages/shared` can reproduce a purchase from the transaction's slot for tests. Predictability is harmless: positions carry no value before the draw.

### 6.2 Axis shuffle

Inputs: `value` = the 32-byte revealed Entropy value.

```
fn axis(value, label):                 // label = b"home" or b"away"
    seed = sha256(value || label)
    a = [0,1,2,3,4,5,6,7,8,9]
    for i in 9 down to 1:
        r = sha256(seed || [i])
        j = u64_le(r[0..8]) mod (i + 1)
        swap(a[i], a[j])
    return a
home_axis = axis(value, b"home"); away_axis = axis(value, b"away")
```

Lane `l` (0–4) of an axis covers digits `a[l]` and `a[l + 5]`. Each lane covers exactly two digits and the five lanes partition 0–9.

### 6.3 Winner

Inputs: `home`, `away` cumulative scores for the quarter (u16), both axes.

```
hd = home mod 10; ad = away mod 10
col = the l in 0..5 with hd in {home_axis[l], home_axis[l+5]}
row = the l in 0..5 with ad in {away_axis[l], away_axis[l+5]}
box = row × 5 + col          // 0–24; label = box + 1
```

Columns are the home team (across the top), rows the away team (down the side). Exactly one box matches for any pair of scores.

### 6.4 Allowlist root and proof

Inputs: the allowed wallets (32-byte keys), deduplicated and sorted bytewise ascending before anything is hashed, so the same set always gives the same root and a client can recompute a pool's root from a list it is shown.

```
leaf(w)      = sha256([0x00] || w)
node(a, b)   = sha256([0x01] || min(a, b) || max(a, b))      // bytewise order; a proof carries no direction bits
level 0      = [leaf(w) for w in wallets]
level k + 1  = [node(l[2i], l[2i+1]) for pairs in level k]; an unpaired last element is carried up unchanged
root         = the single element of the top level; one wallet → root = leaf(w)
proof(w)     = the sibling of w's node at each level, bottom up (no entry for a level where it was carried up)
verify(root, w, proof) = fold(leaf(w), proof, node) == root, with len(proof) ≤ 32
```

The leading byte separates leaves from nodes so no interior node can be presented as a wallet. `buy` on an `Allowlist` pool runs `verify` for the buyer (`AllowlistProofInvalid` on a false result or a proof longer than 32); `packages/shared` builds roots and proofs and both are cross-tested through `allowlist.json`.

## 7. Events

All events are additive: fields are appended, never removed or reordered. Every event carries `pool` (or `game` for game events) and the Unix time.

Events are emitted with Anchor's `emit_cpi!` (a self-CPI whose instruction data is the event), not `emit!` (program logs). Logs are truncated by the runtime when a transaction logs too much, and the indexer, the app and third parties treat `QuarterSettled` as the only proof of a result, so a result must never be lost to truncation. ORE does the same with its `Log` instruction for the same reason. `emit_cpi!` adds the event-authority PDA and the program itself to every emitting instruction's account list; the SDK supplies them.

| Event | Fields |
|---|---|
| `ConfigUpdated` | full config snapshot |
| `OverrideSet` / `OverrideClosed` | wallet, values |
| `GameCreated` | game, key, scheduled_kickoff |
| `KickoffUpdated` | game, old, new |
| `ScoresPosted` | game, quarter, home, away, is_final, had_overtime |
| `GameMarked` | game, status |
| `PoolCreated` | pool, game, creator, token, mint, price, preset, access_type, creator_addon_bps, integrator, integrator_bps, platform_fee, creator_fee, integrator_fee |
| `BoxesBought` | pool, buyer, boxes (0-based indices), count, sold_after |
| `PoolLocked` | pool, locked_at |
| `Sponsored` | pool, sponsor, amount, sponsored_total |
| `BoxSponsored` | pool, sponsor, box_index, amount, sponsored_total (2026-10-21) |
| `GateKeyRotated` | pool |
| `VarSet` | pool, var, end_at, commit (Step 5b) |
| `VarReplaced` | pool, old_var, new_var, end_at, replacements, commit (Step 5b) |
| `VarSampled` | pool, var, sampler, slot, end_at, slot_hash |
| `DigitsDrawn` | pool, var, value, home_axis, away_axis |
| `QuarterSettled` | pool, quarter, home, away, box (`box_index` in the IDL: `box` is a Rust keyword), winner, amount, fees_paid_now, platform_fee, creator_fee, integrator_fee |
| `PoolCancelled` | pool |
| `BoxesReturned` / `BoxesSplit` / `BoxesReclaimed` | pool, owner, boxes, amount |
| `SponsorshipReturned` / `SponsorshipClosed` | pool, sponsor, amount |
| `PoolClosed` | pool, destination, dust |

Clients show a box as **won** only on `QuarterSettled`; nothing else is a result.

## 8. Errors

Numbered from 6000 (Anchor custom errors). Names are the contract; numbers follow declaration order and are frozen once the program ships.

`Unauthorized`, `Paused`, `GameNotScheduled`, `GameAlreadyMarked`, `SalesClosed`, `KickoffInPast`, `KickoffOutOfBounds`, `KickoffUpdateTooLate`, `QuarterOutOfOrder`, `QuarterTooSoon`, `ScoreDecreased`, `FinalFlagMismatch`, `TokenDisabled`, `PriceOffLadder`, `InvalidPreset`, `InvalidAccessType`, `GateKeyMissing`, `GateKeyNotSigner`, `AllowlistProofInvalid`, `AddonBudgetExceeded`, `IntegratorMismatch`, `OpenPoolLimit`, `OwnBoxLimit`, `OverrideRequired`, `NothingToBuy`, `TooManyBoxes`, `PoolNotOpen`, `PoolNotLocked`, `PoolNotDrawn`, `SponsorshipTooSmall`, `SponsorshipCapExceeded`, `VarAlreadySet`, `VarNotSet`, `VarMismatch`, `VarNotEntropy`, `VarProviderMismatch`, `VarNotFresh`, `VarNotRevealed`, `VarNotSampledHere`, `SampleWindowMissed`, `VarFallbackHash`, `TooManyVarReplacements`, `AlreadyDrawn`, `ScoresNotPosted`, `WinnerMismatch`, `FeeAccountMismatch`, `NotReturnable`, `FeesAlreadyPaid`, `NotSuspended`, `NotSplittable`, `ReclaimTooEarly`, `NotOwner`, `NothingToReturn`, `SponsorshipsStillOpen`, `BoxesStillOutstanding`, `PoolNotTerminal`, `CounterNotEmpty`, `UnsupportedMintExtension`, `MathOverflow`, `InvalidConfig`, `InvalidGameKey`, `InvalidGameStatus`, `SampleTooEarly`, `VarAlreadySampled`, `VarCommitMismatch`, `BoxAlreadySponsored`, `VarEndAtMismatch`, `SampleWindowOpen`, `DrawAfterScores`, `DrawAfterKickoff`, `GameSuspended`, `VarAfterKickoff`.

`InvalidConfig` (6059) is the error for a violated §3.1 or §3.6 invariant on any write (`initialize`, `update_config`, `set_wallet_override`), and for a `TokenRule` whose shape does not fit its index (index 0 is native SOL with the default mint and program; a rule with the default mint elsewhere is a disabled placeholder; a rule with a mint needs that mint account passed, matching key, owner and decimals). `default_preset` outside 0–2 is `InvalidPreset`; a mint carrying any of the seven Token-2022 extensions §5.4 lists (`TransferFeeConfig`, `TransferHook`, `PermanentDelegate`, `NonTransferable`, `DefaultAccountState`, `Pausable`, `ConfidentialTransferMint`) is `UnsupportedMintExtension`. It was added in Step 2, after the list above had been written and before anything shipped, so every other number is unchanged.

`InvalidGameKey` (6060) is the error for a `create_game` key that breaks the §2 rules (`week` outside 1–22 and not a preseason week with `preseason_enabled`; a team index of 32 or more; `home == away`). `InvalidGameStatus` (6061) is the error for a `mark_game` whose `new_status` is not a mark (`Scheduled`, `Final`) or is `Postponed`/`Cancelled` once a quarter has been posted. Both were added in Step 3, the same way, before anything shipped.

`SampleTooEarly` (6062) is `sample_var` before `var.end_at`, and `VarAlreadySampled` (6063) is a second `sample_var` on a pool with a sample recorded, or `replace_var` on one (§4.4). Both added in Step 5. `VarCommitMismatch` (6064) is `draw` on a `Var` whose revealed `seed` does not hash to the commit `set_var` recorded on the pool; added in Step 5b with the `var_commit` field. `BoxAlreadySponsored` (6065) is `sponsor_box` on a box that already carries a mark, or a `box_index` of 25 or more; added 2026-10-21 with `sponsor_box`. Three were added by the 2026-10-23 internal audit (`docs/audits/2026-10-23-internal-audit.md`): `VarEndAtMismatch` (6066) is `sample_var` or `draw` on a `Var` whose `end_at` is not the `pool.var_end_at` that `set_var` recorded, the re-open binding in §4.4; `SampleWindowOpen` (6067) is `replace_var` while `SlotHashes` still holds the recorded end slot, or before it; `DrawAfterScores` (6068) is `draw` on a pool whose game already has a quarter posted. Two by the 2026-10-24 internal audit (`docs/audits/2026-10-24-internal-audit.md`): `DrawAfterKickoff` (6069) is `draw` once `DRAW_GRACE` has passed since the earlier of the game's scheduled and recorded kickoff, whatever is posted (at kickoff itself until the 2026-11-02 grace); `GameSuspended` (6070) is `settle` on a game the admin has marked `Suspended`. One by the 2026-11-02 draw grace: `VarAfterKickoff` (6071) is `set_var` or `replace_var` at or after that kickoff. Seventy-two in all.

`OverrideRequired` (6023) is reserved and never raised: the override slot is a required account of `create_pool` and `buy` (§3.6), so there is no way to omit it; the number stays because the list is frozen in declaration order. `FeesAlreadyPaid` (6047) was reserved the same way through Step 6 (`settle` moves the fees exactly when `!fees_paid` and the quarter's prize is non-zero, and there is no separate fee instruction to repeat) and is raised from Step 7 on by `cancel_pool`, `return_sponsorship` and `reclaim_sponsorship` on a pool whose fees have been paid (§4.6): the pool can only be split, and the sponsorship is committed.

The §4.6 block, by instruction: `NotReturnable` (6046) is `return_boxes` with no precondition holding (a `Settled` or `Split` pool included), `cancel_pool` outside `Open`/`Locked`/`Drawn`, `reclaim` or `reclaim_sponsorship` on a `Settled` pool, and `return_sponsorship` on a pool that is not `Returned`; `NotSuspended` (6048) is `split` on a game not marked suspended; `NotSplittable` (6049) is `split` before any payout or outside `Drawn`/`Split`; `ReclaimTooEarly` (6050) is `reclaim` or `reclaim_sponsorship` before `scheduled_kickoff + RECLAIM_DELAY`; `NotOwner` (6051) is `reclaim` by a wallet that owns no box in the pool; `NothingToReturn` (6052) is a `return_boxes`, `split` or `reclaim` that would change nothing (the retry of a finished batch; a second reclaim); `PoolNotTerminal` (6055) is also `close_sponsorship` outside `Settled`/`Split`.

The gating block (§4.3 `buy`, from Step 8): `GateKeyMissing` (6016) is `create_pool` with `access_type == Link` and a default `gate_key`, or `rotate_gate_key` to the default key; `GateKeyNotSigner` (6017) is `buy` on a `Link` pool whose `gate_key` account is absent, is another key, or did not sign; `AllowlistProofInvalid` (6018) is `buy` on an `Allowlist` pool whose proof is longer than 32 entries or does not fold to `allowlist_root` (§6.4).

Client-side account mistakes on the §4.3 and §4.6 instructions fail with Anchor's own constraint errors, not with a code from this list (see the end of §4.3 and the §4.6 preamble: a substituted sponsor wallet is `ConstraintAddress`, a token account that is not the derived ATA is `RequireKeysEqViolated`, a missing counter on the call that needs it is `ConstraintAccountIsNone`).

## 9. State machines

### Game

```
Scheduled --mark--> Postponed | Cancelled      (only while quarters_posted == 0)
Scheduled --mark--> Suspended                  (any time before Final)
Scheduled --post_scores(4)--> Final
Scheduled --update_kickoff--> Scheduled   (only while quarters_posted == 0 and now < recorded_kickoff)
Scheduled --post_scores(1..3)--> Scheduled
```

Terminal: `Postponed`, `Cancelled`, `Suspended`, `Final`.

### Pool

```
Open   --buy (25th)-------------> Locked
Open   --return_boxes (kickoff passed) | cancel_pool | return_boxes (game marked) | reclaim / reclaim_sponsorship--> Returned
Locked --set_var (before kickoff), sample_var, draw (before kickoff + DRAW_GRACE)--> Drawn
Locked --return_boxes (undrawn: at kickoff with no Var, else at kickoff + DRAW_GRACE) | cancel_pool | return_boxes (game marked / suspended, no payout) | reclaim / reclaim_sponsorship--> Returned
Drawn  --settle × 4 (game not Suspended)--> Settled
Drawn  --cancel_pool | return_boxes (game marked / suspended, no payout) | reclaim / reclaim_sponsorship (no payout)--> Returned
Drawn  --split (suspended, after payout) | reclaim (after payout)--> Split
Settled | Returned | Split --close_pool--> (account closed)
```

Terminal: `Settled`, `Returned`, `Split`. `sponsor` is allowed in `Open`, `Locked` and `Drawn` while `now < recorded_kickoff`. `return_boxes` and `reclaim` keep paying boxes inside `Returned`, `split` and `reclaim` inside `Split`, until every sold box has its bit set; the status does not change again.

## 10. Invariants the test suite must prove

- Money: at every point, vault balance = the §3.4 invariant; total out over a pool's life = total in; no instruction can move funds to an account other than a box owner, a sponsor's recorded wallet, `fee_wallet`, `creator`, or `integrator`.
- Ordering: quarters settle in order; scores post in order and never decrease; no settlement without a draw and none on a suspended game; no draw without a sampled, revealed `Var` recorded on the pool whose seed hashes to the commit recorded there; no `Var` replaced once a sample is recorded.
- Timing: no `buy`/`sponsor` at or after `recorded_kickoff`; no `return_boxes` (unfilled) before it; no `set_var`/`replace_var` at or after the earlier of `scheduled_kickoff` and `recorded_kickoff`, no `draw` from `DRAW_GRACE` after it, and no `return_boxes` (undrawn) before the draw window has closed; no `update_kickoff` once it has passed; no `reclaim` before `scheduled_kickoff + 30 d` regardless of `update_kickoff`.
- Authority: every admin instruction fails with the keeper's key and vice versa; `replace_var` and `mark_game` and `cancel_pool` are admin-only; the keeper never supplies a destination the program doesn't verify.
- Limits: price ladder, presets, add-on budget, open-pool and own-box caps with override precedence, sponsorship minimum and cap.
- Fees: independent of `sponsored_total`; paid exactly once; never paid on a returned pool; `FinalOnly` pays them with the final.
- Rent: every closable account closes to the specified destination; nothing is left un-closable in any terminal state.
- Layout: a snapshot test freezes account byte offsets and event schemas after Step 8; changes are additive only. The snapshot is `programs/mybarpool/tests/fixtures/schema-snapshot.json` (every account's fields in order with its size, every event's fields in order, every instruction's discriminator, arguments and account list, every error's name and code) and `tests/schema.rs` compares the committed IDL to it, allowing only: a new instruction, a new event, a new field at the end of an event, a new error with the next code, and a new account field placed immediately before `reserved` with `reserved` shrinking by exactly its size. An instruction's account list is not additive — a new account changes the client — so the 2026-10-23 audit, which added `game` to `draw`, `slot_hashes` to `replace_var` and the Memo program to the seven paying instructions, re-froze the snapshot (`UPDATE_SCHEMA_SNAPSHOT=1`) before the first mainnet deployment, as did the 2026-11-10 audit, which added the integrator account to `create_pool`; after it the snapshot is only ever extended.
- Composability: no instruction reads the instructions sysvar or depends on its position in the transaction or on its neighbours. Wallets add instructions of their own — Seed Vault Wallet appends Lighthouse assertion instructions after the dApp's — so the test suite runs every user-facing instruction with unrelated instructions before and after it (a memo, a compute-budget change, a Lighthouse-style assertion against the signer's balance) and expects identical results.
- Account types, so that nothing locks funds by over-checking: a wallet that is only a PDA seed or a payout destination (`creator`, `integrator`, `fee_wallet`, a box owner, `sponsorship.wallet`) is `UncheckedAccount` with an `address`/`has_one` constraint in every instruction after the one that creates the account it seeds, never `SystemAccount` — if that wallet's owner ever changes (it becomes a token account, say), `close_pool` and the return paths must still work (OtterSec's `overconstrained_seed_account` lint). Every CPI target (`system_program`, the token programs, `ENTROPY_PROGRAM`) is a fixed address, never a caller-supplied program (`arbitrary_cpi_call`). Every account whose data is read after a CPI is reloaded first (`missing_account_reload`). The full `anchor-lints` set runs in CI and must be clean.
