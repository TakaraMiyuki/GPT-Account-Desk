import type { PriceData } from './price-feed';

export const plusPriceReference = 7;

export function plusMarket(context: PriceData['current'] | undefined, health: number | null, now: number) {
  const overall = context?.sources?.overall;
  const quote = !context || context.stale || now - context.time >= 7200 || context.time > now + 300
    ? null : context.sources?.marketplace ?? (overall?.selfHosted === false ? overall : null);
  if (!quote || health === null) return {quote, rating: null};

  const priceScore = Math.min(100, Math.max(0, 50 + 100 * (plusPriceReference - quote.price) / plusPriceReference));
  const score = Math.round(.65 * (100 - health) + .35 * priceScore);
  const grade = score >= 70 ? 'A' : score >= 55 ? 'B' : score >= 40 ? 'C' : 'D';
  return {quote, rating: {score, grade}};
}
