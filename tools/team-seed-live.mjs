import { createCipheriv, createHash, createHmac, hkdfSync, randomBytes } from 'node:crypto';

const [base, teamId, token, teamKeyB64] = process.argv.slice(2);
if (!base || !teamId || !token || !teamKeyB64) {
  console.error('usage: node tools/team-seed-live.mjs <https-base> <team-id> <token> <team-key-base64>');
  process.exit(2);
}
const teamKey = Buffer.from(teamKeyB64, 'base64');
if (teamKey.length !== 32) {
  console.error('team key must decode to 32 bytes');
  process.exit(2);
}
const email = 'live@example.com';
const password = 'live-password';
const now = Math.floor(Date.now() / 1000);

function uuidv5(name) {
  const namespace = Buffer.from('6ba7b8119dad11d180b400c04fd430c8', 'hex');
  const hash = createHash('sha1').update(Buffer.concat([namespace, Buffer.from(name)])).digest().subarray(0, 16);
  hash[6] = (hash[6] & 0x0f) | 0x50;
  hash[8] = (hash[8] & 0x3f) | 0x80;
  const hex = hash.toString('hex');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

const aliasKey = Buffer.from(hkdfSync('sha256', teamKey, Buffer.from('account-desk-team'),
  Buffer.from('account-desk-alias-v1'), 32));
const aeadKey = Buffer.from(hkdfSync('sha256', teamKey, Buffer.from('account-desk-team'),
  Buffer.from('account-desk-aead-v1'), 32));
const identityKey = createHmac('sha256', aliasKey).update(Buffer.from(`email\0${email}`)).digest('hex');
const remoteId = uuidv5(`account-desk:${teamId}:${identityKey}`);
const bundle = {
  schema: 1,
  number: '777',
  email,
  previousEmail: '',
  plan: 'plus',
  availability: 'available',
  rebind: 'unchanged',
  rebindDate: '',
  subscriptionPurchaseDate: '',
  subscriptionPurchaseTime: '',
  twoFactor: 'authenticator',
  notes: 'Funnel 自动导入测试',
  tags: ['team'],
  verifiedAt: null,
  updatedAt: now,
  password,
  totp: 'GEZDGNBVGY3TQOJQ',
};
const nonce = randomBytes(12);
const cipher = createCipheriv('aes-256-gcm', aeadKey, nonce);
cipher.setAAD(Buffer.from(`account-desk-secret-v1\0${teamId}\0${remoteId}\0${1}\0${1}`));
const secret = {
  nonce: nonce.toString('base64'),
  ciphertext: Buffer.concat([cipher.update(Buffer.from(JSON.stringify(bundle))), cipher.final(), cipher.getAuthTag()])
    .toString('base64'),
};
const headers = {
  authorization: `Bearer ${token}`,
  'content-type': 'application/json',
};
const create = await fetch(`${base.replace(/\/$/, '')}/v1/accounts`, {
  method: 'POST',
  headers,
  body: JSON.stringify({
    remoteId,
    label: 'l***@example.com',
    plan: 'plus',
    identityKey,
    keyVersion: 1,
    secret,
  }),
});
if (create.status === 201) {
  console.log(`seeded ${remoteId}`);
  process.exit(0);
}
if (create.status !== 409) {
  console.error(`create failed: HTTP ${create.status} ${await create.text()}`);
  process.exit(1);
}
const list = await fetch(`${base.replace(/\/$/, '')}/v1/accounts`, {headers});
if (!list.ok) {
  console.error(`list failed: HTTP ${list.status}`);
  process.exit(1);
}
const accounts = await list.json();
const existing = accounts.find(account => account.remoteId === remoteId);
if (!existing) {
  console.error('remoteId conflict but account not found');
  process.exit(1);
}
const patch = await fetch(`${base.replace(/\/$/, '')}/v1/accounts/${remoteId}`, {
  method: 'PATCH',
  headers,
  body: JSON.stringify({
    baseRevision: existing.revision,
    identityKey,
    keyVersion: 1,
    secret,
  }),
});
if (!patch.ok) {
  console.error(`update failed: HTTP ${patch.status} ${await patch.text()}`);
  process.exit(1);
}
console.log(`updated ${remoteId}`);
