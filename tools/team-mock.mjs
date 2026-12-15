import http from 'node:http';
import { appendFileSync, existsSync, readFileSync } from 'node:fs';
import { createCipheriv, createHash, createHmac, hkdfSync, randomBytes } from 'node:crypto';

const port = Number(process.argv[2] ?? 19762);
const logPath = process.env.TEAM_MOCK_LOG;
const teamId = '11111111-1111-4111-8111-111111111111';
const remoteId = '22222222-2222-4222-8222-222222222222';
const teamKey = Buffer.alloc(32, 0x42);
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
function identityFor(email) {
  return createHmac('sha256', aliasKey).update(Buffer.from(`email\0${email}`)).digest('hex');
}
function remoteIdFor(identity) {
  return uuidv5(`account-desk:${teamId}:${identity}`);
}
function encryptSecret(remoteId, bundle, revision = 1, keyVersion = 1) {
  const nonce = randomBytes(12);
  const cipher = createCipheriv('aes-256-gcm', aeadKey, nonce);
  cipher.setAAD(Buffer.from(`account-desk-secret-v1\0${teamId}\0${remoteId}\0${revision}\0${keyVersion}`));
  return {
    nonce: nonce.toString('base64'),
    ciphertext: Buffer.concat([cipher.update(Buffer.from(JSON.stringify(bundle))), cipher.final(), cipher.getAuthTag()])
      .toString('base64'),
  };
}
function bundleFor(number, email, password, notes) {
  return {
    schema: 1,
    number,
    email,
    previousEmail: '',
    plan: 'plus',
    availability: 'available',
    rebind: 'unchanged',
    rebindDate: '',
    subscriptionPurchaseDate: '',
    subscriptionPurchaseTime: '',
    twoFactor: 'authenticator',
    notes,
    tags: ['team'],
    verifiedAt: null,
    updatedAt: now - 5,
    password,
    totp: 'GEZDGNBVGY3TQOJQ',
  };
}
const importedIdentity = identityFor('imported@example.com');
const importedId = remoteIdFor(importedIdentity);
const secretEnvelope = encryptSecret(importedId,
  bundleFor('777', 'imported@example.com', 'imported-password', '团队自动导入测试'));
const atlasIdentity = identityFor('atlas@example.com');
const atlasId = remoteIdFor(atlasIdentity);
const atlasEnvelope = encryptSecret(atlasId,
  bundleFor('GPT-001', 'atlas@example.com', 'team-conflict-password', '团队冲突版本'));

const shared = {
  remoteId,
  label: 'a***@example.com',
  plan: 'plus',
  owner: 'Alice',
  createdAt: now - 120,
  updatedAt: now - 10,
  revision: 0,
  keyVersion: null,
  identityKey: null,
  hasSecret: false,
  latest: {
    observedAt: now - 10,
    plan: 'plus',
    availability: 'available',
    state: 'connected',
    quota: {
      windows: [{usedPercent: 42, durationMinutes: 300, resetsAt: now + 3600}],
      resetCards: 1,
      nextCardExpiry: now + 7200,
      cardExpiries: [now + 7200],
      status: 'available',
    },
    onlineVerifiedAt: now - 10,
    sourceUser: 'Alice',
  },
};
const imported = {
  remoteId: importedId,
  label: 'i***@example.com',
  plan: 'plus',
  owner: 'Alice',
  createdAt: now - 60,
  updatedAt: now - 5,
  revision: 1,
  keyVersion: 1,
  identityKey: importedIdentity,
  hasSecret: true,
  secret: secretEnvelope,
  latest: {
    observedAt: now - 5,
    plan: 'plus',
    availability: 'available',
    state: 'connected',
    quota: {
      windows: [{usedPercent: 20, durationMinutes: 300, resetsAt: now + 3600}],
      resetCards: 0,
      nextCardExpiry: null,
      cardExpiries: [],
      status: 'available',
    },
    onlineVerifiedAt: now - 5,
    sourceUser: 'Alice',
  },
};
const atlas = {
  remoteId: atlasId,
  label: 'a***@example.com',
  plan: 'plus',
  owner: 'Alice',
  createdAt: now - 30,
  updatedAt: now - 3,
  revision: 1,
  keyVersion: 1,
  identityKey: atlasIdentity,
  hasSecret: true,
  secret: atlasEnvelope,
  latest: null,
};
const deleted = new Set();
// The remote quota must already exist. Team mode never bulk-publishes the fixture.
const miraIdentity = identityFor('mira@example.com');
const mira = {...shared, label:'m***@example.com', remoteId:remoteIdFor(miraIdentity),identityKey:miraIdentity};
const accounts = new Map([[shared.remoteId, shared],[mira.remoteId,mira], [imported.remoteId, imported], [atlas.remoteId, atlas]]);
const events = [
  {id: 1, kind: 'account.created', accountId: shared.remoteId, payload: {remoteId: shared.remoteId, label: shared.label, plan: shared.plan, owner: shared.owner}, createdAt: shared.createdAt},
  {id: 2, kind: 'account.created', accountId: imported.remoteId, payload: {remoteId: imported.remoteId, label: imported.label, plan: imported.plan, owner: imported.owner}, createdAt: imported.createdAt},
  {id: 3, kind: 'account.created', accountId: atlas.remoteId, payload: {remoteId: atlas.remoteId, label: atlas.label, plan: atlas.plan, owner: atlas.owner}, createdAt: atlas.createdAt},
];
let nextEvent = 4;
const team = {
  teamId,
  teamName: 'QA Team',
  userId: '33333333-3333-4333-8333-333333333333',
  userName: 'Alice',
  protocolVersion: 2,
  capabilities: ['memberUsageV1','secretBatchV1'],
  role:'member',
  usage:[{userId:'44444444-4444-4444-8444-444444444444',userName:'小周',accountId:atlasId,markedAt:now-86400}],
};

function record(method, path, body) {
  if (!logPath) return;
  try {
    appendFileSync(logPath, JSON.stringify({method, path, body}) + '\n');
  } catch {}
}

function publicAccount(account, includeSecret) {
  const copy = {...account};
  delete copy.secret;
  if (includeSecret && account.secret) copy.secret = account.secret;
  return copy;
}

function pushEvent(kind, account) {
  events.push({
    id: nextEvent++,
    kind,
    accountId: account.remoteId,
    payload: {remoteId: account.remoteId, label: account.label, plan: account.plan, owner: account.owner},
    createdAt: now,
  });
}

const server = http.createServer((req, res) => {
  const url = new URL(req.url ?? '/', `http://127.0.0.1:${port}`);
  const chunks = [];
  req.on('data', chunk => chunks.push(chunk));
  req.on('end', () => {
    const body = Buffer.concat(chunks).toString('utf8');
    record(req.method ?? 'GET', url.pathname + (url.search || ''), body);
    res.setHeader('content-type', 'application/json');
    if (url.pathname === '/health') {
      res.end(JSON.stringify({status: 'ok'}));
      return;
    }
    if (url.pathname === '/v1/team') {
      const scenario = logPath && existsSync(logPath + '.mode') ? readFileSync(logPath + '.mode','utf8') : '';
      if (scenario === 'delayed-error') {
        setTimeout(() => res.writeHead(503).end('{}'), 1200);
        return;
      }
      if (scenario === 'directory') {
        const directory = Object.fromEntries([...accounts.keys()].map((id,index) => [id, {
          number:index+1, author:team.userId, assignee:null, version:0, level:1,
          maintenance:false, claims:[], grants:{},
        }]));
        res.end(JSON.stringify({...team,role:'viewer',workspace:{
          device:'qa',time:now,cursor:3,directory,members:[],devices:[],activity:[],audit:[],
        }}));
        return;
      }
      res.end(JSON.stringify(team));
      return;
    }
    if (url.pathname === '/v1/me/usage' && req.method === 'PUT') {
      const {accountId} = JSON.parse(body);
      team.usage = team.usage.filter(row => row.userId !== team.userId);
      if (accountId) team.usage.push({accountId,userId:team.userId,userName:team.userName,markedAt:now});
      res.writeHead(204).end();
      return;
    }
    if (url.pathname === '/v1/accounts/secrets' && req.method === 'POST') {
      res.end(JSON.stringify(JSON.parse(body).map(id => publicAccount(accounts.get(id),true))));
      return;
    }
    if (url.pathname === '/v1/me' && req.method === 'PATCH') {
      team.userName = JSON.parse(body).name;
      for (const account of accounts.values()) {
        if (account.canDelete) account.owner = team.userName;
      }
      res.end(JSON.stringify(team));
      return;
    }
    if (url.pathname === '/v1/events') {
      const since = Number(url.searchParams.get('since') ?? '0');
      res.end(JSON.stringify(events.filter(event => event.id > since)));
      return;
    }
    if (url.pathname === '/v1/accounts' && req.method === 'GET') {
      const includeSecret = url.searchParams.get('include') === 'secret';
      res.end(JSON.stringify([...accounts.values()].map(account => publicAccount(account, includeSecret))));
      return;
    }
    if (url.pathname === '/v1/accounts' && req.method === 'POST') {
      const request = JSON.parse(body || '{}');
      if (accounts.has(request.remoteId) || deleted.has(request.remoteId)) {
        res.statusCode = 409;
        res.end(JSON.stringify({error: {code: 'conflict', message: 'remoteId exists'}}));
        return;
      }
      const account = {
        remoteId: request.remoteId,
        label: request.label,
        plan: request.plan,
        owner: team.userName,
        canDelete: true,
        createdAt: now,
        updatedAt: now,
        revision: request.secret ? 1 : 0,
        keyVersion: request.secret ? request.keyVersion ?? null : null,
        identityKey: request.identityKey ?? null,
        hasSecret: !!request.secret,
        secret: request.secret,
        // A teammate has a recent quota even though this device needs to sign in.
        latest: request.label === 'm***@example.com' ? shared.latest : null,
      };
      accounts.set(account.remoteId, account);
      pushEvent('account.created', account);
      res.statusCode = 201;
      res.end(JSON.stringify(publicAccount(account, false)));
      return;
    }
    if (url.pathname.startsWith('/v1/accounts/') && req.method === 'DELETE') {
      const account = accounts.get(url.pathname.split('/').pop());
      if (!account?.canDelete) {
        res.writeHead(account ? 403 : 404).end();
        return;
      }
      accounts.delete(account.remoteId);
      deleted.add(account.remoteId);
      pushEvent('account.deleted', account);
      res.writeHead(204).end();
      return;
    }
    if (url.pathname.startsWith('/v1/accounts/') && req.method === 'PATCH') {
      const account = accounts.get(url.pathname.split('/').pop());
      if (!account) {
        res.statusCode = 404;
        res.end(JSON.stringify({error: {code: 'not_found', message: 'not found'}}));
        return;
      }
      const request = JSON.parse(body || '{}');
      if (request.secret && request.baseRevision !== account.revision) {
        res.statusCode = 409;
        res.end(JSON.stringify({error: {code: 'conflict', message: 'revision conflict'}}));
        return;
      }
      if (request.label != null) account.label = request.label;
      if (request.plan != null) account.plan = request.plan;
      if (request.identityKey != null) account.identityKey = request.identityKey;
      if (request.secret) {
        account.secret = request.secret;
        account.keyVersion = request.keyVersion;
        account.revision += 1;
        account.hasSecret = true;
      }
      account.updatedAt = now;
      pushEvent('account.updated', account);
      res.end(JSON.stringify(publicAccount(account, false)));
      return;
    }
    if (url.pathname === '/v1/observations' && req.method === 'POST') {
      res.end(JSON.stringify({accepted: 1}));
      return;
    }
    res.statusCode = 404;
    res.end(JSON.stringify({error: {code: 'not_found', message: 'not found'}}));
  });
});

server.listen(port, '127.0.0.1');
