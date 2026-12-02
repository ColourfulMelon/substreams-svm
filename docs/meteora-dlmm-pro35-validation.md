# Meteora DLMM Pro native swaps

Meteora DLMM Pro (`dPro1D5wiqnGMH8vMDG23jh35btTHoWdyqXjqkqxe8n`) had no decoder: its swap legs were kept only as `token_exchange_unclassified` candidates, and a trade made only through it produced no row. This adds `PROTOCOL_METEORA_DLMM_PRO = 86` (`meteora_dlmm_pro`) for its `swap` instruction.

## Source

The layout comes from the IDL Meteora publishes with its SDK, [`MeteoraAg/dlmm-pro-sdk`](https://github.com/MeteoraAg/dlmm-pro-sdk) at commit `908b1d8c46c26b86b0b42ad3ce2a6db787a238a8`, file `commons/idls/dlmm_pro.json` (MIT). The file and its hash are kept in `dex-swaps/fixtures/swap-coverage/dlmm-pro35/`. The program has no on-chain IDL account. Meteora's documentation calls DLMM Pro a beta that may change; a changed layout fails the checks below and produces no row.

## What a row requires

1. **The instruction.** Discriminator `swap`, exactly 28 bytes (two `u64` and an empty remaining-accounts vector), a positive input amount, and the fixed accounts the IDL pins: pool authority, memo program, event authority and the program itself. No referral account. Both reserves must be the pool's program-derived accounts, `["reserve", mint, pool]`, so a caller cannot name another vault, mint or pool.
2. **The token calls.** Exactly three completed calls directly under the swap, in this order: `TransferChecked` from the user's input account to the input reserve signed by the user, `TransferChecked` from the output reserve to the user's output account signed by the pool authority, and the event. Each transfer must use the token program and mint the instruction declares for that side.
3. **The event.** The program's own `EvtSwap` self-call, 171 bytes, through the event authority. Its pool, direction, input and output amounts must equal the instruction's and the transfers'; nothing may be left unfilled and the host fee must be zero.
4. **Transfer fees.** The row reports the user's debit and what reached the user. A Token-2022 fee the existing receipt proof establishes (mint registry or balance ledger) must equal the fee the event reports.

The direction is not an argument. The first token call decides it, and the event must agree.

## Left out on purpose

- Swaps with a referral account. A third token call pays the host fee; one was seen (kept as a rejected original) and its accounting is not yet proved.
- Partial fills (`amount_left` above zero) and transfer-hook mints (non-empty remaining-account slices). Neither was seen in the samples.
- Limit orders and liquidity instructions. They are not swaps.

## Evidence

`dex-swaps/fixtures/swap-coverage/dlmm-pro35/` holds nine unmodified finalized `getTransaction` results from slots 476349764 to 476495408 (2026-12-01 and 2026-12-02), their protobuf form, the owned mint account of the one fee-bearing mint, and `independent-oracle.cjs`. The oracle derives every expected row from the raw transactions and the IDL alone, and checks each input reserve's balance change against the net input. Run `node independent-oracle.cjs` in that folder; it fails if `cases.tsv`, `rejected.tsv`, `fees.tsv` or `manifest.json` differ from what the originals give.

The seven priced originals cover both directions, the swap at stack heights 1, 2 and 3 (direct, under Jupiter v6 and under a router's nested call), classic and Token-2022 mints on either side, and one Token-2022 input with a 1% transfer fee. The two unpriced originals are a referral swap and an `open_position` with `add_liquidity`.

The protobuf fixtures were converted from the RPC JSON with `rpc-to-pb.cjs` in the same folder. The converter was first checked against 18 existing fixture pairs in this repository (`picon-native27`, `picon-replay27`, `m0-wide27`): every decoded field matched. The byte encoding of repeated integers differs from Firehose originals, so the `.pb` hashes are of the converted files.

Core tests (`meteora_dlmm_pro::tests`):

- Each of the seven originals gives exactly its expected row, and 42 altered copies of each give none: changed opcode, length, amount, slices, every pinned account, either transfer's amount, opcode, roles or depth, the event's source, shape and each field relied on, and a failed invocation.
- With no mint registry, or one whose fee is a basis point too high, every row is unchanged: the reserve's balance ledger still proves the receipt.
- The referral swap and the liquidity calls give no DLMM Pro row.

## Replay outside the fixtures

Two further samples of finalized transactions that name the program were replayed through `dex-swaps/examples/audit.rs`, built once from this change and once from the unchanged decoder (`5b2eae39`), with no mint registry supplied:

| Sample | Slots | Transactions | DLMM Pro swaps | Rows expected | Rows decoded, identical | Existing rows changed |
| --- | --- | --- | --- | --- | --- | --- |
| First | 476493526 to 476495408 | 72 | 46 | 45 (one referral swap left out) | 45 | 0 of 71 |
| Second | 476495686 to 476499864 | 160 | 46 | 46 | 46 | 0 of 78 |

Expected rows were derived separately from the raw transactions (instruction accounts, the token program's transfer calls, the event's reported output fee). No decoded row differed, none was missing and none was unexpected. Every row the unchanged decoder produced is still produced byte for byte; the only additions are the DLMM Pro rows. Jupiter v6 route legs through DLMM Pro, which had no pool before, now resolve to the DLMM Pro pool and stay rejected as duplicates of the native row. The DLMM Pro instructions still reported as unclassified in the second sample are two `open_position` calls.

The samples are not retained in the repository; the nine fixtures are. All 221 `dex-swaps` tests pass with default and with production features, the 15 `svm-dex` tests pass, and the production WASM build (`--no-default-features --features substreams`) compiles.

## Not established

This is a bounded sample from two days of a beta program. It does not prove coverage of every pool configuration, of exact-output or price-impact variants (the IDL has none today), or of historical transactions before the sample. The protobuf bindings were regenerated with `make -C proto protogen`. No packaged replay against `v0.5.2-pluto.34` was run before release: the packed modules had not processed real blocks through a Substreams endpoint when `v0.5.2-pluto.35` was tagged, and the owner chose to deploy without it. The ClickHouse enum extension is a deploy step.
