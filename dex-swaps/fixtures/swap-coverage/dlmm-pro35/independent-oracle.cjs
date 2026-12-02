// node independent-oracle.cjs [--write]
// Derives every expected row from the unmodified getTransaction results alone, without the Rust decoder:
// the swap instruction's accounts, the token program's own TransferChecked calls under it, and the
// owned mint's transfer-fee extension. With --write it rewrites cases.tsv, fees.tsv and manifest.json;
// without it, it fails if the committed files differ.
const fs = require('fs'), crypto = require('crypto'), dir = __dirname;
const ALPHABET = '123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz';
const b58 = (text) => { let n = 0n; for (const c of text) n = n * 58n + BigInt(ALPHABET.indexOf(c)); const hex = n.toString(16); const body = Buffer.from(hex.length % 2 ? `0${hex}` : hex, 'hex'); return Buffer.concat([Buffer.alloc([...text].findIndex((c) => c !== '1') < 0 ? text.length : [...text].findIndex((c) => c !== '1')), n === 0n ? Buffer.alloc(0) : body]); };
const assert = (ok, message) => { if (!ok) throw new Error(message); };
const sha = (bytes) => crypto.createHash('sha256').update(bytes).digest('hex');
const PROGRAM = 'dPro1D5wiqnGMH8vMDG23jh35btTHoWdyqXjqkqxe8n', TOKEN_2022 = 'TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb';
const idl = JSON.parse(fs.readFileSync(`${dir}/primary-dlmm-pro-idl.json`, 'utf8'));
assert(idl.address === PROGRAM, 'IDL is for this program');
const swap = idl.instructions.find((ix) => ix.name === 'swap'), position = Object.fromEntries(swap.accounts.map((a, i) => [a.name, i]));
const parse = (text) => JSON.parse(text, (k, v, c) => (typeof v === 'number' && Number.isInteger(v) && !Number.isSafeInteger(v) ? c.source : v));

// Transfer-fee schedules from the owned mint accounts kept beside the transactions.
const fees = {};
for (const file of fs.readdirSync(dir).filter((f) => f.endsWith('.mint.json'))) {
    const { context, value } = JSON.parse(fs.readFileSync(`${dir}/${file}`, 'utf8')), data = Buffer.from(value.data[0], 'base64');
    assert(value.owner === TOKEN_2022 && data[165] === 1, 'owned Token-2022 mint');
    for (let o = 166; o + 4 <= data.length;) { const type = data.readUInt16LE(o), length = data.readUInt16LE(o + 2); if (type === 0) break;
        if (type === 1) { const at = o + 4 + 72, read = (b) => ({ epoch: data.readBigUInt64LE(b), max: data.readBigUInt64LE(b + 8), bps: data.readUInt16LE(b + 16) }); fees[file.replace('.mint.json', '')] = { older: read(at), newer: read(at + 18), slot: context.slot }; }
        o += 4 + length; }
}
const cases = [], rejected = [], manifest = [];
for (const file of fs.readdirSync(dir).filter((f) => f.endsWith('.rpc.json')).sort()) {
    const text = fs.readFileSync(`${dir}/${file}`), rpc = parse(text.toString()).result, signature = file.replace('.rpc.json', '');
    assert(rpc.transaction.signatures[0] === signature && !rpc.meta.err, 'successful original');
    const keys = [...rpc.transaction.message.accountKeys, ...(rpc.meta.loadedAddresses?.writable ?? []), ...(rpc.meta.loadedAddresses?.readonly ?? [])];
    const walk = []; rpc.transaction.message.instructions.forEach((ix, top) => { walk.push({ ...ix, height: 1 }); for (const inner of rpc.meta.innerInstructions.find((g) => g.index === top)?.instructions ?? []) walk.push({ ...inner, height: inner.stackHeight }); });
    const epoch = Math.floor(rpc.slot / 432000); let rows = 0; const reasons = [];
    walk.forEach((ix, at) => {
        if (keys[ix.programIdIndex] !== PROGRAM) return;
        const data = b58(ix.data), name = idl.instructions.find((known) => Buffer.from(known.discriminator).equals(data.subarray(0, 8)))?.name;
        if (data.subarray(0, 8).equals(Buffer.from([228, 69, 165, 46, 81, 203, 154, 29]))) return; // the event self-call
        if (name !== 'swap') return reasons.push(name);
        const a = ix.accounts.map((n) => keys[n]), children = []; for (let k = at + 1; k < walk.length && walk[k].height > ix.height; k += 1) children.push(walk[k]);
        const transfers = children.filter((c) => keys[c.programIdIndex] !== PROGRAM).map((c) => { const d = b58(c.data), ca = c.accounts.map((n) => keys[n]); assert(d[0] === 12 && d.length === 10 && ca.length === 4, 'TransferChecked'); return { program: keys[c.programIdIndex], from: ca[0], mint: ca[1], to: ca[2], authority: ca[3], amount: d.readBigUInt64LE(1) }; });
        if (a[position.referral] !== PROGRAM) return reasons.push('swap with a referral account');
        assert(transfers.length === 2, 'two principal transfers');
        const [input, output] = transfers;
        assert(input.from === a[position.user_token_in] && input.authority === a[position.user] && output.to === a[position.user_token_out] && output.authority === a[position.pool_authority], 'user and pool authority roles');
        const xToY = input.to === a[position.reserve_x];
        assert(input.to === a[xToY ? position.reserve_x : position.reserve_y] && output.from === a[xToY ? position.reserve_y : position.reserve_x], 'reserves');
        assert(input.mint === a[xToY ? position.token_x_mint : position.token_y_mint] && output.mint === a[xToY ? position.token_y_mint : position.token_x_mint], 'mints');
        assert(input.amount === data.readBigUInt64LE(8), 'declared input is what left the user');
        // Token-2022 fee: ceil(amount * bps / 10000), capped; the schedule in force at this epoch.
        const received = (mint, amount) => { const f = fees[mint]; if (!f) return amount; const s = f.newer.epoch <= BigInt(epoch) ? f.newer : f.older; assert(s.epoch <= BigInt(epoch), 'fee schedule covers the slot'); const fee = (amount * BigInt(s.bps) + 9999n) / 10000n; return amount - (fee > s.max ? s.max : fee); };
        // The pool's reserve balance must have moved by exactly what it received and paid, when nothing else touched it.
        const reserveIn = keys.indexOf(input.to), before = rpc.meta.preTokenBalances.find((b) => b.accountIndex === reserveIn), after = rpc.meta.postTokenBalances.find((b) => b.accountIndex === reserveIn);
        const touches = walk.filter((w) => w.accounts.map((n) => keys[n]).includes(input.to) && [TOKEN_2022, 'TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA'].includes(keys[w.programIdIndex])).length;
        if (touches === 1) assert(BigInt(after.uiTokenAmount.amount) - BigInt(before.uiTokenAmount.amount) === received(input.mint, input.amount), 'reserve received the net input');
        cases.push([signature, at, a[position.pool], a[position.user], input.mint, input.amount, output.mint, received(output.mint, output.amount), rpc.slot, ix.height, touches === 1 ? 'reserve-balance-checked' : 'reserve-shared'].join('\t'));
        rows += 1;
    });
    if (!rows) rejected.push([signature, [...new Set(reasons)].join(' + '), rpc.slot].join('\t'));
    manifest.push({ signature, slot: rpc.slot, blockTime: rpc.blockTime, rpcSha256: sha(text), pbSha256: sha(fs.readFileSync(`${dir}/${signature}.pb`)) });
}
const feeLines = Object.entries(fees).map(([mint, f]) => { assert(f.older.bps === f.newer.bps && f.older.max === f.newer.max, 'one schedule'); return [mint, f.newer.bps, f.newer.max, f.newer.epoch, f.slot].join('\t'); });
const files = { 'cases.tsv': cases.join('\n') + '\n', 'rejected.tsv': rejected.join('\n') + '\n', 'fees.tsv': feeLines.join('\n') + '\n', 'manifest.json': JSON.stringify(manifest, null, 2) + '\n' };
for (const [name, body] of Object.entries(files)) { if (process.argv.includes('--write')) fs.writeFileSync(`${dir}/${name}`, body); else assert(fs.readFileSync(`${dir}/${name}`, 'utf8') === body, `${name} differs from the originals`); }
console.log(`originals ${manifest.length}; priced swaps ${cases.length}; not priced ${rejected.length}; fee mints ${feeLines.length}`);
