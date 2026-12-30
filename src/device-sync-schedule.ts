// Unsent account edits remain in the encrypted vault,
// so a new session always starts by reconciling against the committed baseline.
import type {Account, DeviceState} from './domain';

// Watch verified local values only. Verification clocks and reporter IDs
// never schedule an upload. Rust checks identity again before merging.
export function quotaSignature(accounts: Account[], space: DeviceState) {
  if(space.external||space.suspended)return '';
  const rows:string[]=[];
  for(const a of accounts){
    const o=a.observed, q=o?.quota;
    if(!Object.hasOwn(space.accounts,a.id)||a.pendingEmail)continue;
    if(a.manualQuota)rows.push(JSON.stringify([a.id,a.manualQuota]));
    if(!a.desktopCurrent||!q||!o?.onlineVerifiedAt||o.state!=='connected'||o.identityUnverified||!o.userId)continue;
    rows.push(JSON.stringify([a.id,q.status,q.windows,q.skydive,q.resetCards,q.nextCardExpiry,q.cardExpiries]));
  }
  return rows.sort().join('|');
}

export class DeviceSyncSchedule {
  private periodic = 0;
  private edited = Infinity;
  private retry = 0;
  private failures = 0;
  private random: () => number;

  constructor(random = Math.random) {
    this.random = random;
  }
  changed(now: number) {
    this.edited = now + 1_000;
  }
  quotaChanged(now:number) {
    this.edited = Math.min(this.edited, now + 10_000);
  }
  remoteChanged(now:number) {
    this.periodic = Math.min(this.periodic, now + 90_000 + this.random()*60_000);
  }
  reconnect(now: number) {
    this.retry = 0;
    this.periodic = now + this.random() * 5_000;
  }
  due(now: number) {
    return now >= this.retry && now >= Math.min(this.periodic, this.edited);
  }
  start() {
    // An edit or reconnect during the request must survive its completion.
    this.edited = this.periodic = Infinity;
  }
  finish(now: number, failed: boolean) {
    if (!failed) {
      this.failures = this.retry = 0;
      this.periodic = Math.min(this.periodic, now + 480_000 + this.random() * 240_000);
      return false;
    }
    this.failures++;
    const delay = Math.min(900_000, 60_000 * 2 ** Math.min(4, this.failures - 1));
    this.retry = now + delay * (0.95 + this.random() * 0.05);
    this.periodic = this.retry;
    return this.failures >= 4;
  }
}
