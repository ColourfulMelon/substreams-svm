// node rpc-to-pb.cjs <protobufjs module dir> <rpc.json> <out.pb | -> [--compare existing.pb]
// Converts an unmodified getTransaction result (encoding "json") into sf.solana.type.v1.ConfirmedTransaction bytes,
// the form the decoder's tests read. Checked against existing fixture pairs with --compare: every decoded field matched.
const fs = require('fs');
const pb = require(require('path').resolve(process.argv[2]));
const ALPHABET = '123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz';
const b58 = (text) => { let n = 0n; for (const c of text) n = n * 58n + BigInt(ALPHABET.indexOf(c)); const hex = n.toString(16); const lead = [...text].findIndex((c) => c !== '1'); return Buffer.concat([Buffer.alloc(lead < 0 ? text.length : lead), n === 0n ? Buffer.alloc(0) : Buffer.from(hex.length % 2 ? `0${hex}` : hex, 'hex')]); };
const T = pb.parse(fs.readFileSync(`${__dirname}/../picon-native27/original-solana-schema.proto`, 'utf8'), { keepCase: true }).root.lookupType('sf.solana.type.v1.ConfirmedTransaction');
// Keep u64 values exact: integers beyond 2^53 are re-read from the source text.
const parse = (text) => JSON.parse(text, (k, v, c) => (typeof v === 'number' && Number.isInteger(v) && !Number.isSafeInteger(v) ? c.source : v));
function convert(rpc) {
    const m = rpc.transaction.message, s = rpc.meta;
    const balance = (b) => ({ account_index: b.accountIndex, mint: b.mint, ui_token_amount: { ui_amount: b.uiTokenAmount.uiAmount ?? 0, decimals: b.uiTokenAmount.decimals, amount: b.uiTokenAmount.amount, ui_amount_string: b.uiTokenAmount.uiAmountString }, owner: b.owner ?? '', program_id: b.programId ?? '' });
    const versioned = rpc.version !== 'legacy' && rpc.version !== undefined;
    return {
        transaction: {
            signatures: rpc.transaction.signatures.map(b58),
            message: {
                header: { num_required_signatures: m.header.numRequiredSignatures, num_readonly_signed_accounts: m.header.numReadonlySignedAccounts, num_readonly_unsigned_accounts: m.header.numReadonlyUnsignedAccounts },
                account_keys: m.accountKeys.map(b58), recent_blockhash: b58(m.recentBlockhash),
                instructions: m.instructions.map((ix) => ({ program_id_index: ix.programIdIndex, accounts: Buffer.from(ix.accounts), data: b58(ix.data) })),
                versioned,
                address_table_lookups: (m.addressTableLookups ?? []).map((l) => ({ account_key: b58(l.accountKey), writable_indexes: Buffer.from(l.writableIndexes), readonly_indexes: Buffer.from(l.readonlyIndexes) })),
            },
        },
        meta: {
            fee: String(s.fee), pre_balances: s.preBalances.map(String), post_balances: s.postBalances.map(String),
            inner_instructions: (s.innerInstructions ?? []).map((g) => ({ index: g.index, instructions: g.instructions.map((ix) => ({ program_id_index: ix.programIdIndex, accounts: Buffer.from(ix.accounts), data: b58(ix.data), stack_height: ix.stackHeight })) })),
            log_messages: s.logMessages ?? [], pre_token_balances: (s.preTokenBalances ?? []).map(balance), post_token_balances: (s.postTokenBalances ?? []).map(balance),
            loaded_writable_addresses: (s.loadedAddresses?.writable ?? []).map(b58), loaded_readonly_addresses: (s.loadedAddresses?.readonly ?? []).map(b58),
            ...(s.returnData ? { return_data: { program_id: b58(s.returnData.programId), data: Buffer.from(s.returnData.data[0], 'base64') } } : {}),
            ...(s.computeUnitsConsumed !== undefined ? { compute_units_consumed: String(s.computeUnitsConsumed) } : {}),
        },
    };
}
const [input, output, flag, existing] = process.argv.slice(3);
const raw = parse(fs.readFileSync(input, 'utf8')); const rpc = raw.result ?? raw;
if (rpc.meta.err) throw new Error('failed transaction');
// Firehose originals omit proto3 default values; do the same so the bytes match theirs.
const KEEP = new Set(['stack_height', 'compute_units_consumed']);
const prune = (value) => { if (Array.isArray(value)) return value.map(prune); if (Buffer.isBuffer(value) || typeof value !== 'object' || value === null) return value;
    return Object.fromEntries(Object.entries(value).filter(([k, v]) => KEEP.has(k) || !(v === 0 || v === '0' && k === 'fee' || v === '' || v === false || Buffer.isBuffer(v) && v.length === 0)).map(([k, v]) => [k, prune(v)])); };
const message = prune(convert(rpc));
const bytes = Buffer.from(T.encode(T.fromObject(message)).finish());
if (output !== '-') fs.writeFileSync(output, bytes);
if (flag === '--compare') {
    const theirs = fs.readFileSync(existing); const plain = (b) => T.toObject(T.decode(b), { longs: String, bytes: String, defaults: false });
    const a = plain(bytes), b = plain(theirs); const diff = [];
    const walk = (x, y, path) => { if (typeof x !== 'object' || x === null || typeof y !== 'object' || y === null) { if (x !== y) diff.push(`${path}: mine=${JSON.stringify(x)?.slice(0, 80)} theirs=${JSON.stringify(y)?.slice(0, 80)}`); return; } for (const k of new Set([...Object.keys(x), ...Object.keys(y)])) walk(x[k], y[k], `${path}.${k}`); };
    walk(a, b, ''); console.log(`bytes mine ${bytes.length} theirs ${theirs.length} identical ${bytes.equals(theirs)}; field differences ${diff.length}`); diff.slice(0, 25).forEach((d) => console.log('  ', d));
}
