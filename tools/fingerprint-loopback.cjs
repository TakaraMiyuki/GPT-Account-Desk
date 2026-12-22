// Only serves synthetic Codex CLI traffic in the isolated integration test.
const http = require('node:http');
const fs = require('node:fs');
const {tokens} = JSON.parse(fs.readFileSync('auth.json','utf8'));
if (tokens.account_id !== 'workspace' || tokens.refresh_token || !tokens.access_token.endsWith('.mock')) {
  throw new Error('Expected an access-only fixture');
}
const server = http.createServer((req,res)=>{
  req.resume();
  if (req.url === '/refresh') {
    fs.appendFileSync('requests','!');
    return res.writeHead(401).end();
  }
  if (req.url.startsWith('/backend-api/wham/accounts/check')) {
    return res.end(JSON.stringify({accounts:[{id:'workspace',workspace_backend_origin:origin,account_routing_override:'NO_CONSTRAINT'}],default_account_id:'workspace'}));
  }
  if (req.url !== '/v1/responses') return res.end(req.url.includes('models')?'{"models":[]}':'{}');
  if (req.headers.authorization !== 'Bearer '+tokens.access_token || req.headers['chatgpt-account-id'] !== 'workspace') {
    return res.writeHead(401).end('{"error":{"message":"missing fixture authorization"}}');
  }
  fs.appendFileSync('requests','x');
  const text=Array.from({length:350},(_,i)=>(i*53+13)%300+1).join(', ');
  const item={id:'msg_1',type:'message',role:'assistant',phase:'final_answer',content:[{type:'output_text',text}]};
  const events=[
    {type:'response.created',response:{id:'resp_001',status:'in_progress'}},
    {type:'response.output_item.done',item},
    {type:'response.completed',response:{id:'resp_001',status:'completed',output:[item]}}
  ];
  res.writeHead(200,{'Content-Type':'text/event-stream'});
  res.end(events.map(event=>'event: '+event.type+'\ndata: '+JSON.stringify(event)+'\n\n').join(''));
});
let origin;
server.listen(0,'127.0.0.1',()=>{
  origin='http://127.0.0.1:'+server.address().port;
  console.log(server.address().port);
});
process.stdin.resume();
process.stdin.on('end',()=>server.close());
