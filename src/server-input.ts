const ZERO_WIDTH = /[\u200B-\u200D\uFEFF]/g;

export function cleanTokenInput(
  raw: string,
  options?: { lowercase?: boolean; stripPadding?: boolean },
): string {
  let cleaned = raw.replace(ZERO_WIDTH, '').replace(/\s+/g, '');
  if (options?.lowercase) cleaned = cleaned.toLowerCase();
  if (options?.stripPadding) cleaned = cleaned.replace(/=+$/, '');
  return cleaned;
}

export function sanitizeDeviceName(raw: string): string {
  return raw
    .replace(ZERO_WIDTH, '')
    .replace(/[\x00-\x1f\x7f-\x9f]/g, ' ')
    .replace(/ {2,}/g, ' ');
}

function isLoopbackHost(host: string): boolean {
  const bare = host.toLowerCase();
  return bare === 'localhost' || bare === '127.0.0.1' || bare === '[::1]' || bare === '::1';
}

export function normalizeServerInput(
  raw: string,
  options?: { allowLoopbackHttp?: boolean },
): string {
  let text = raw
    .replace(ZERO_WIDTH, '')
    .trim()
    .replace(/^["'`<]+|["'`>]+$/g, '')
    .trim();
  if (!text) return '';
  if (/[\s\\]/.test(text)) return text;
  const hasScheme = /^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(text);
  const hasNonHttpOpaqueScheme =
    !hasScheme && /^[a-zA-Z][a-zA-Z0-9+.-]*:(?!\d+(?:[/?#]|$))/.test(text);
  if (!hasScheme && !hasNonHttpOpaqueScheme) {
    const authority = text.split('/')[0] ?? '';
    const host = authority.startsWith('[')
      ? authority.slice(0, authority.indexOf(']') + 1)
      : authority.split(':')[0] ?? '';
    const scheme = options?.allowLoopbackHttp && isLoopbackHost(host) ? 'http://' : 'https://';
    text = scheme + text;
  }
  try {
    const parsed = new URL(text);
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return text;
    if (parsed.username || parsed.password || parsed.search || parsed.hash || /[?#]/.test(text)) return text;
    let pathname = parsed.pathname.replace(/\/+$/, '');
    if (['/readyz', '/healthz', '/v1/device-books'].includes(pathname)) pathname = '';
    const origin = parsed.origin.toLowerCase();
    return `${origin}${pathname}${parsed.search}${parsed.hash}`.replace(/\/+$/, '');
  } catch {
    return text.replace(/\/+$/, '');
  }
}
