// Only timers live here. Unsent account edits remain in the encrypted vault,
// so a new session always starts by reconciling against the committed baseline.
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
    this.edited = now + 30_000;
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
      this.periodic = Math.min(this.periodic, now + 180_000 + this.random() * 120_000);
      return false;
    }
    this.failures++;
    const delay = Math.min(900_000, 60_000 * 2 ** Math.min(4, this.failures - 1));
    this.retry = now + delay * (0.95 + this.random() * 0.05);
    this.periodic = this.retry;
    return this.failures >= 4;
  }
}
