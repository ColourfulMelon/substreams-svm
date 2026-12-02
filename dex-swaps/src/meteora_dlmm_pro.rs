//! Meteora DLMM Pro `swap`, from the IDL Meteora publishes with its SDK.
//! A row needs three things to agree: the instruction's fixed accounts, its two
//! principal token CPIs, and the program's own `EvtSwap` self-call.
//!
//! Left out on purpose until finalized originals are sampled: swaps with a
//! referral account (a third token CPI pays the host fee), partial fills and
//! transfer-hook mints (non-empty remaining-account slices).
use crate::native_venues::Layout;
use proto::pb::dex::swaps::v1::Protocol;
use std::collections::HashSet;
use substreams_solana::block_view::InstructionView;
use substreams_solana_idls::spl::{token, token_2022};
use substreams_solana_macro::b58;

pub(crate) const PROGRAM_ID: [u8; 32] = b58!("dPro1D5wiqnGMH8vMDG23jh35btTHoWdyqXjqkqxe8n");
const POOL_AUTHORITY: [u8; 32] = b58!("FSUXyUKbTJ4A5Ccz5M6Uo4J2myc3RsDKTPU9vZwyeXru");
const EVENT_AUTHORITY: [u8; 32] = b58!("6D8NF9HL6eTrheURXz9fLvrL1L7Uzfy5JAA2bCAUEN13");
const MEMO: [u8; 32] = b58!("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr");
const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
const EVENT_CPI: [u8; 8] = [228, 69, 165, 46, 81, 203, 154, 29];
const EVT_SWAP: [u8; 8] = [27, 60, 21, 213, 138, 170, 187, 147];

// Account positions of `swap`. Tick arrays follow the program account.
const POOL: usize = 0;
const AUTHORITY: usize = 1;
const RESERVES: [usize; 2] = [3, 4];
const USER_IN: usize = 5;
const USER_OUT: usize = 6;
const REFERRAL: usize = 7;
const MINTS: [usize; 2] = [8, 9];
const USER: usize = 11;
const TOKEN_PROGRAMS: [usize; 2] = [12, 13];
const MEMO_PROGRAM: usize = 14;
const EVENT_AUTHORITY_ACCOUNT: usize = 15;
const PROGRAM: usize = 16;

pub(crate) fn layout(ix: &InstructionView) -> Option<Layout> {
    let accounts = ix.accounts();
    let data = ix.data();
    // `SwapParameters` (two u64) and an empty `RemainingAccountsInfo` vector.
    if ix.program_id().0.as_slice() != PROGRAM_ID || data.len() != 28 || data[..8] != SWAP || data[24..] != [0; 4] || accounts.len() <= PROGRAM {
        return None;
    }
    let key = |position: usize| accounts[position].0.as_slice();
    // An absent optional account is passed as the program itself.
    if key(AUTHORITY) != POOL_AUTHORITY
        || key(REFERRAL) != PROGRAM_ID
        || key(MEMO_PROGRAM) != MEMO
        || key(EVENT_AUTHORITY_ACCOUNT) != EVENT_AUTHORITY
        || key(PROGRAM) != PROGRAM_ID
        || TOKEN_PROGRAMS.iter().any(|&position| ![token::PROGRAM_ID.as_slice(), token_2022::PROGRAM_ID.as_slice()].contains(&key(position)))
        || key(MINTS[0]) == key(MINTS[1])
        || key(USER_IN) == key(USER_OUT)
    {
        return None;
    }
    // Each reserve is the pool's own account for that mint, so a caller cannot
    // name another vault, another mint or another pool's reserve.
    let program = solana_pubkey::Pubkey::new_from_array(PROGRAM_ID);
    for side in 0..2 {
        let reserve = solana_pubkey::Pubkey::find_program_address(&[b"reserve", key(MINTS[side]), key(POOL)], &program).0;
        if key(RESERVES[side]) != reserve.as_ref() {
            return None;
        }
    }
    let amount = u64::from_le_bytes(data[8..16].try_into().ok()?);
    if amount == 0 {
        return None;
    }
    Some(Layout {
        protocol: Protocol::MeteoraDlmmPro,
        pool: POOL,
        authority: USER,
        // The direction is not an argument: the input account's first token
        // CPI decides it, so both reserve orders are offered to the verifier.
        users: [USER_IN, USER_OUT],
        vaults: RESERVES,
        amount,
        minimum_output: u64::from_le_bytes(data[16..24].try_into().ok()?),
        exact_input: true,
        input_limit: false,
        input_first: false,
        fixed_users: true,
    })
}

/// What the swap's own calls and event say moved, before token transfer fees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Receipt {
    gross_in: u64,
    gross_out: u64,
    fee_in: u64,
    fee_out: u64,
}

impl Receipt {
    /// The user's debit and what reached the user, as the swap row reports them.
    pub(crate) fn user_amounts(self) -> Option<(u64, u64)> {
        Some((self.gross_in, self.gross_out.checked_sub(self.fee_out)?))
    }

    /// The verifier's two scoped transfers must be this swap's first two calls
    /// and carry these amounts. A transfer fee the mint registry proves must
    /// equal the fee the program reported.
    pub(crate) fn matches(self, source: u32, input: u32, input_amounts: &[u64], input_net: bool, output: u32, output_amounts: &[u64], output_net: bool) -> bool {
        input == source + 1
            && output == source + 2
            && input_amounts.first() == Some(&self.gross_in)
            && output_amounts.first() == Some(&self.gross_out)
            && output_net
            && self.user_amounts().map(|amounts| amounts.1) == output_amounts.iter().min().copied()
            && (!input_net || self.gross_in.checked_sub(self.fee_in) == input_amounts.iter().min().copied())
    }
}

pub(crate) fn settlement(source: u32, ix: &InstructionView, calls: &[InstructionView], successful: &HashSet<u32>) -> Option<Receipt> {
    layout(ix)?;
    let accounts = ix.accounts();
    let key = |position: usize| accounts[position].0.as_slice();
    let depth = if ix.is_root() { 1 } else { ix.stack_height() };
    // Exactly: user to reserve, reserve to user, event. Nothing nested.
    if depth == 0 || calls.len() != 3 || (0..=3).any(|offset| !successful.contains(&(source + offset))) || calls.iter().any(|call| call.is_root() || call.stack_height() != depth + 1) {
        return None;
    }
    // `TransferChecked` with a single authority: source, mint, destination, authority.
    let transfer = |call: &InstructionView, side: usize, roles: [usize; 4]| -> Option<u64> {
        let data = call.data();
        let called = call.accounts();
        if call.program_id().0.as_slice() != key(TOKEN_PROGRAMS[side]) || data.len() != 10 || data[0] != 12 || called.len() != 4 || called.iter().zip(roles).any(|(account, role)| account.0.as_slice() != key(role)) {
            return None;
        }
        Some(u64::from_le_bytes(data[1..9].try_into().ok()?))
    };
    let (x_to_y, gross_in) = match transfer(&calls[0], 0, [USER_IN, MINTS[0], RESERVES[0], USER]) {
        Some(amount) => (true, amount),
        None => (false, transfer(&calls[0], 1, [USER_IN, MINTS[1], RESERVES[1], USER])?),
    };
    let out = usize::from(x_to_y);
    let gross_out = transfer(&calls[1], out, [RESERVES[out], MINTS[out], USER_OUT, AUTHORITY])?;

    let event = calls[2].data();
    let emitted_by = calls[2].accounts();
    if calls[2].program_id().0.as_slice() != PROGRAM_ID || emitted_by.len() != 1 || emitted_by[0].0.as_slice() != EVENT_AUTHORITY || event.len() != 171 || event[..8] != EVENT_CPI || event[8..16] != EVT_SWAP {
        return None;
    }
    // EvtSwap: pool, two ticks, two sqrt prices, then the fields read here.
    let field = |offset: usize| event[offset..offset + 8].try_into().map(u64::from_le_bytes).ok();
    let (amount_in, amount_left, amount_out, fee_in, fee_out, host_fee) = (field(89)?, field(97)?, field(105)?, field(113)?, field(121)?, field(153)?);
    let declared = u64::from_le_bytes(ix.data()[8..16].try_into().ok()?);
    if event[16..48] != *key(POOL)
        || event[88] != u8::from(x_to_y)
        || amount_in != gross_in
        || amount_in != declared
        || amount_left != 0
        || amount_out != gross_out
        || gross_out == 0
        || fee_in > gross_in
        || fee_out >= gross_out
        || host_fee != 0
    {
        return None;
    }
    Some(Receipt { gross_in, gross_out, fee_in, fee_out })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token_fees::TransferFee;
    use substreams_solana::{base58, pb::sf::solana::r#type::v1::ConfirmedTransaction};

    const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/swap-coverage/dlmm-pro35");

    fn original(signature: &str) -> ConfirmedTransaction {
        substreams::proto::decode::<ConfirmedTransaction>(&std::fs::read(format!("{FIXTURES}/{signature}.pb")).unwrap()).unwrap()
    }

    /// The mint registry as production holds it: a Token-2022 mint without a
    /// fee extension proves a zero fee; `fees.tsv` lists the mints that have one.
    fn decode(tx: &ConfirmedTransaction, basis_points_delta: u16) -> Vec<proto::pb::dex::swaps::v1::Swap> {
        let fees: Vec<(Vec<u8>, TransferFee)> = include_str!("../fixtures/swap-coverage/dlmm-pro35/fees.tsv")
            .lines()
            .map(|line| {
                let f: Vec<_> = line.split('\t').collect();
                (base58::decode(f[0]).unwrap(), TransferFee { basis_points: f[1].parse::<u16>().unwrap() + basis_points_delta, maximum_fee: f[2].parse().unwrap() })
            })
            .collect();
        crate::process_transaction_with_metadata(tx.clone(), None, |_, _| None, |_, _| None, |mint, _| {
            Some(fees.iter().find(|(known, _)| known.as_slice() == mint).map_or(TransferFee { basis_points: 0, maximum_fee: 0 }, |(_, fee)| *fee))
        })
        .map_or(Vec::new(), |decoded| decoded.swaps)
    }

    /// Edit the instruction at a position of the transaction's instruction walk.
    fn edit(tx: &mut ConfirmedTransaction, position: usize, change: impl FnOnce(&mut Vec<u8>, &mut Vec<u8>, Option<&mut Option<u32>>)) {
        let top_level = tx.transaction.as_option().unwrap().message.as_option().unwrap().instructions.len();
        let mut at = 0;
        for top in 0..top_level {
            if at == position {
                let n = &mut tx.transaction.as_option_mut().unwrap().message.as_option_mut().unwrap().instructions[top];
                return change(&mut n.accounts, &mut n.data, None);
            }
            at += 1;
            for group in tx.meta.as_option_mut().unwrap().inner_instructions.iter_mut().filter(|group| group.index as usize == top) {
                for n in &mut group.instructions {
                    if at == position {
                        return change(&mut n.accounts, &mut n.data, Some(&mut n.stack_height));
                    }
                    at += 1;
                }
            }
        }
        panic!("no instruction at {position}");
    }

    #[test]
    fn finalized_swaps_need_the_instruction_both_transfers_and_the_event_to_agree() {
        let mut originals = 0;
        for line in include_str!("../fixtures/swap-coverage/dlmm-pro35/cases.tsv").lines() {
            let f: Vec<_> = line.split('\t').collect();
            let source = f[1].parse::<u32>().unwrap();
            let tx = original(f[0]);
            originals += 1;
            let ours = |swaps: &[proto::pb::dex::swaps::v1::Swap]| swaps.iter().filter(|swap| swap.source_index == Some(source)).cloned().collect::<Vec<_>>();
            let rows = ours(&decode(&tx, 0));
            assert_eq!(rows.len(), 1, "{}", f[0]);
            let row = &rows[0];
            assert!(row.transfer_verified);
            assert_eq!(row.protocol, Protocol::MeteoraDlmmPro);
            assert_eq!(row.amm, PROGRAM_ID);
            assert_eq!(row.source_transfer_index, Some(source + 1));
            assert_eq!(
                (base58::encode(&row.amm_pool), base58::encode(&row.user), base58::encode(&row.input_mint), row.input_amount, base58::encode(&row.output_mint), row.output_amount),
                (f[2].into(), f[3].into(), f[4].into(), f[5].parse().unwrap(), f[6].into(), f[7].parse().unwrap()),
                "{}",
                f[0]
            );

            let position = source as usize;
            for mode in 0..39 {
                let mut wrong = tx.clone();
                match mode {
                    // The swap instruction: opcode, length, amount, slices and every pinned account.
                    0 => edit(&mut wrong, position, |_, data, _| data[0] ^= 1),
                    1 => edit(&mut wrong, position, |_, data, _| data.push(0)),
                    2 => edit(&mut wrong, position, |_, data, _| data[8] ^= 1),
                    3 => edit(&mut wrong, position, |_, data, _| data[24] = 1),
                    4 => edit(&mut wrong, position, |a, _, _| a.swap(RESERVES[0], RESERVES[1])),
                    5 => edit(&mut wrong, position, |a, _, _| a.swap(MINTS[0], MINTS[1])),
                    6 => edit(&mut wrong, position, |a, _, _| a[AUTHORITY] = a[POOL]),
                    7 => edit(&mut wrong, position, |a, _, _| a[REFERRAL] = a[USER_IN]),
                    8 => edit(&mut wrong, position, |a, _, _| a[MEMO_PROGRAM] = a[POOL]),
                    9 => edit(&mut wrong, position, |a, _, _| a[EVENT_AUTHORITY_ACCOUNT] = a[POOL]),
                    10 => edit(&mut wrong, position, |a, _, _| a[PROGRAM] = a[POOL]),
                    11 => edit(&mut wrong, position, |a, _, _| a[TOKEN_PROGRAMS[0]] = a[MEMO_PROGRAM]),
                    12 => edit(&mut wrong, position, |a, _, _| a[TOKEN_PROGRAMS[1]] = a[MEMO_PROGRAM]),
                    13 => edit(&mut wrong, position, |a, _, _| a[POOL] = a[10]),
                    14 => edit(&mut wrong, position, |a, _, _| a[USER_OUT] = a[USER_IN]),
                    15 => edit(&mut wrong, position, |a, _, _| a.truncate(PROGRAM)),
                    // Either token call: amount, opcode, each account role, depth.
                    16..=29 => edit(&mut wrong, position + 1 + (mode - 16) / 7, |a, data, height| match (mode - 16) % 7 {
                        0 => data[1] ^= 1,
                        1 => data[0] = 3,
                        2 => a.swap(0, 2),
                        3 => a[1] = a[0],
                        4 => a[3] = a[0],
                        5 => a.push(a[0]),
                        _ => *height.unwrap() = Some(99),
                    }),
                    // The event: where it came from, its shape and every field relied on.
                    30..=37 => edit(&mut wrong, position + 3, |a, data, _| match mode {
                        30 => data[8] ^= 1,
                        31 => data.push(0),
                        32 => data[16] ^= 1,
                        33 => data[88] ^= 1,
                        34 => data[89] ^= 1,
                        35 => data[97] = 1,
                        36 => data[105] ^= 1,
                        _ => a[0] = 0,
                    }),
                    // The swap's invocation did not complete.
                    _ => wrong.meta.as_option_mut().unwrap().log_messages.iter_mut().filter(|log| **log == format!("Program {} success", base58::encode(PROGRAM_ID))).for_each(|log| *log = format!("Program {} failed: mutation", base58::encode(PROGRAM_ID))),
                }
                assert!(ours(&decode(&wrong, 0)).is_empty(), "{} mode {mode}", f[0]);
            }
            // The program's reported transfer fees must match the mint registry's.
            for field in [113, 121, 153] {
                let mut wrong = tx.clone();
                edit(&mut wrong, position + 3, |_, data, _| data[field] ^= 1);
                assert!(ours(&decode(&wrong, 0)).is_empty(), "{} event field {field}", f[0]);
            }
        }
        assert_eq!(originals, 7);
    }

    #[test]
    fn a_missing_or_wrong_mint_registry_never_changes_a_row() {
        let mut kept = [0, 0];
        for line in include_str!("../fixtures/swap-coverage/dlmm-pro35/cases.tsv").lines() {
            let f: Vec<_> = line.split('\t').collect();
            let source = f[1].parse::<u32>().unwrap();
            let tx = original(f[0]);
            let expected: Vec<_> = decode(&tx, 0).into_iter().filter(|swap| swap.source_index == Some(source)).collect();
            // No registry at all, then one whose fee is a basis point too high. The reserve's
            // balance ledger still proves the real receipt, and the event must agree with it.
            let without = crate::process_transaction(tx.clone()).map_or(Vec::new(), |decoded| decoded.swaps);
            for (run, swaps) in [without, decode(&tx, 1)].into_iter().enumerate() {
                let rows: Vec<_> = swaps.into_iter().filter(|swap| swap.source_index == Some(source)).collect();
                assert!(rows.is_empty() || rows == expected, "{} run {run}", f[0]);
                kept[run] += rows.len();
            }
        }
        assert_eq!(kept, [7, 7]);
    }

    #[test]
    fn referral_swaps_and_liquidity_calls_are_not_priced() {
        for line in include_str!("../fixtures/swap-coverage/dlmm-pro35/rejected.tsv").lines() {
            let f: Vec<_> = line.split('\t').collect();
            let tx = original(f[0]);
            assert!(tx.walk_instructions().any(|ix| ix.program_id().0.as_slice() == PROGRAM_ID), "{}", f[0]);
            assert!(decode(&tx, 0).iter().all(|swap| swap.protocol != Protocol::MeteoraDlmmPro && swap.amm != PROGRAM_ID), "{} ({})", f[0], f[1]);
        }
    }
}
