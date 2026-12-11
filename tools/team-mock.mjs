import http from 'node:http';
import { appendFileSync } from 'node:fs';

const port = Number(process.argv[2] ?? 19762);
const logPath = process.env.TEAM_MOCK_LOG;
const teamId = '11111111-1111-4111-8111-111111111111';
const remoteId = '22222222-2222-4222-8222-222222222222';
const now = Math.floor(Date.now() / 1000);
const account = {
  remoteId,
  label: 'a***@example.com',
  plan: 'plus',
  owner: 'Alice',
  createdAt: now - 120,
  updatedAt: now - 10,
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
const event = {
  id: 1,
  kind: 'account.created',
  accountId: remoteId,
  payload: {remoteId, label: account.label, plan: account.plan, owner: account.owner},
  createdAt: now - 120,
};
const team = {
  teamId,
  teamName: 'QA Team',
  userId: '33333333-3333-4333-8333-333333333333',
  userName: 'Alice',
  protocolVersion: 1,
};

function record(method, path, body) {
  if (!logPath) return;
  try {
    appendFileSync(logPath, JSON.stringify({method, path, body}) + '\n');
  } catch {}
}

const server = http.createServer((req, res) => {
  const url = new URL(req.url ?? '/', `http://127.0.0.1:${port}`);
  const chunks = [];
  req.on('data', chunk => chunks.push(chunk));
  req.on('end', () => {
    const body = Buffer.concat(chunks).toString('utf8');
    record(req.method ?? 'GET', url.pathname, body);
    res.setHeader('content-type', 'application/json');
    if (url.pathname === '/health') {
      res.end(JSON.stringify({status: 'ok'}));
      return;
    }
    if (url.pathname === '/v1/team') {
      res.end(JSON.stringify(team));
      return;
    }
    if (url.pathname === '/v1/events') {
      const since = Number(url.searchParams.get('since') ?? '0');
      res.end(JSON.stringify(since < 1 ? [event] : []));
      return;
    }
    if (url.pathname === '/v1/accounts' && req.method === 'GET') {
      res.end(JSON.stringify([account]));
      return;
    }
    if (url.pathname === '/v1/accounts' && req.method === 'POST') {
      res.statusCode = 201;
      res.end('{}');
      return;
    }
    if (url.pathname.startsWith('/v1/accounts/') && req.method === 'PATCH') {
      res.end('{}');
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
