// Fixtures for the /v2 tests: the signed encodings of rightkit-vault-sync, written out here so the tests do not reuse
// the Worker's own helpers. Keys and bodies are synthetic and generated per run.
const toHex = (data) => Buffer.from(data).toString('hex');

export const ZERO = new Uint8Array(32);
export const ZERO_HEX = '0'.repeat(64);

const DOMAIN = {
  op: 'rightkit-vault-sync/op/1',
  opId: 'rightkit-vault-sync/op-id/1',
  chain: 'rightkit-vault-sync/chain/1',
  roster: 'rightkit-vault-sync/roster/1',
  rosterHash: 'rightkit-vault-sync/roster-hash/1',
  deviceId: 'rightkit-vault-sync/device-id/1',
};

const encoder = new TextEncoder();

/** The canonical encoding: a domain label, then length-prefixed fields, integers big endian as u64. */
export class Enc {
  constructor(domain) {
    this.parts = [];
    this.str(domain);
  }
  bytes(field) {
    this.u64(field.length);
    this.parts.push(field);
    return this;
  }
  str(field) {
    return this.bytes(encoder.encode(field));
  }
  u8(v) {
    this.parts.push(Uint8Array.of(v));
    return this;
  }
  u64(v) {
    const b = new Uint8Array(8);
    new DataView(b.buffer).setBigUint64(0, BigInt(v));
    this.parts.push(b);
    return this;
  }
  finish() {
    const total = this.parts.reduce((n, p) => n + p.length, 0);
    const out = new Uint8Array(total);
    let at = 0;
    for (const p of this.parts) {
      out.set(p, at);
      at += p.length;
    }
    return out;
  }
}

export async function sha256(data) {
  return new Uint8Array(await crypto.subtle.digest('SHA-256', data));
}

export async function sign(privateKey, data) {
  return new Uint8Array(await crypto.subtle.sign({ name: 'Ed25519' }, privateKey, data));
}

/** A device: an Ed25519 signing key pair, a 32-byte encryption key (never checked) and its derived id. */
export async function newDevice() {
  const pair = await crypto.subtle.generateKey({ name: 'Ed25519' }, true, ['sign', 'verify']);
  const signKey = new Uint8Array(await crypto.subtle.exportKey('raw', pair.publicKey));
  const encKey = crypto.getRandomValues(new Uint8Array(32));
  const digest = await sha256(new Enc(DOMAIN.deviceId).bytes(signKey).bytes(encKey).finish());
  return { privateKey: pair.privateKey, signKey, encKey, device: toHex(digest.subarray(0, 16)) };
}

function rosterSigningBytes(e) {
  const enc = new Enc(DOMAIN.roster)
    .str(e.account)
    .u64(e.seq)
    .bytes(e.prevHash)
    .u8(e.action === 'enroll' ? 1 : 2)
    .str(e.device)
    .bytes(e.signKey)
    .bytes(e.encKey)
    .str(e.signer)
    .u64(e.logSeq)
    .bytes(e.logLink);
  if (e.pairing === null) enc.u8(0);
  else enc.u8(1).bytes(Uint8Array.from(e.pairing.nonceNew)).bytes(Uint8Array.from(e.pairing.nonceApprover));
  return enc.finish();
}

/**
 * A roster entry as the JSON the client sends, plus its chain hash. `signerPriv` signs it; `subjectPriv` (the new
 * device's private key) countersigns an enrolment.
 */
export async function rosterEntry({
  account,
  seq,
  prevHash = ZERO,
  action,
  device,
  signKey,
  encKey,
  signer,
  signerPriv,
  logSeq = 0,
  logLink = ZERO,
  pairing = null,
  subjectPriv = null,
}) {
  const e = { account, seq, prevHash, action, device, signKey, encKey, signer, logSeq, logLink, pairing };
  const signed = rosterSigningBytes(e);
  const signature = await sign(signerPriv, signed);
  const json = {
    account,
    seq,
    prev_hash: toHex(prevHash),
    action,
    device,
    sign_key: toHex(signKey),
    enc_key: toHex(encKey),
    signer,
    log_seq: logSeq,
    log_link: toHex(logLink),
    pairing: pairing === null ? null : { nonce_new: pairing.nonceNew, nonce_approver: pairing.nonceApprover },
    signature: toHex(signature),
  };
  let subject = new Uint8Array(0);
  if (subjectPriv !== null) {
    subject = await sign(subjectPriv, signed);
    json.subject_signature = toHex(subject);
  }
  const hash = await sha256(
    new Enc(DOMAIN.rosterHash).bytes(signed).bytes(signature).bytes(subject).finish(),
  );
  return { json, hash: toHex(hash) };
}

/**
 * A `put` operation as rightkit-vault-sync serialises it. `op_id` is the envelope hash, so the id covers the signature.
 * `badSignature` flips one bit of the signature before the id is computed: the id is then consistent, the signature not.
 */
export async function putOp({ account, device, privateKey, counter, item, parents = [], rosterSeq = 1, body, badSignature = false }) {
  const ciphertext = encoder.encode(body ?? `synthetic ${account} ${item} ${counter}`);
  const ctHash = await sha256(ciphertext);
  const revision = counter.toString(16).padStart(32, '0');
  const builder = new Enc(DOMAIN.op).str(account).str(device).u64(counter).str('vault').str(item).str(revision).u64(parents.length);
  for (const parent of parents) builder.str(parent);
  const signingBytes = builder.u8(1).u64(1).u64(rosterSeq).bytes(ctHash).finish();
  let signature = await sign(privateKey, signingBytes);
  if (badSignature) signature = signature.map((b, i) => (i === 0 ? b ^ 0x01 : b));
  const opId = await sha256(new Enc(DOMAIN.opId).bytes(signingBytes).bytes(signature).finish());
  return {
    op_id: toHex(opId),
    account,
    device,
    counter,
    collection: 'vault',
    item,
    revision,
    parents,
    kind: 'put',
    key_epoch: 1,
    roster_seq: rosterSeq,
    ciphertext_hash: toHex(ctHash),
    ciphertext: toHex(ciphertext),
    signature: toHex(signature),
  };
}

/** chain_link = H(domain, prev, seq, envelope hash), as the client and the Worker compute it. */
export async function chainLink(prev, seq, opIdHex) {
  const prevBytes = typeof prev === 'string' ? hexToBytes(prev) : prev;
  const envelope = hexToBytes(opIdHex);
  return toHex(await sha256(new Enc(DOMAIN.chain).bytes(prevBytes).u64(seq).bytes(envelope).finish()));
}

export function hexToBytes(hex) {
  return Uint8Array.from(hex.match(/../g).map((h) => parseInt(h, 16)));
}
