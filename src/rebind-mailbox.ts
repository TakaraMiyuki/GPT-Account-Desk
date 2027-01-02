export type SpecifiedMailbox = {
  email: string;
  password: string;
  clientId: string;
  refreshToken: string;
};

export type SpecifiedParseResult = {
  mailbox: SpecifiedMailbox | null;
  error: string;
};

const EMAIL_RE = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;

/**
 * Parse one pasted mailbox record:
 *   email----password----clientId----refreshToken
 *
 * Error messages describe the problem without echoing any part of the pasted
 * text. The backend parses the same record again before use.
 */
export function parseSpecifiedMailbox(raw: string): SpecifiedParseResult {
  const text = raw.replace(/^\uFEFF/, '').trim();
  if (!text) return { mailbox: null, error: '' };
  const lines = text.split(/\r?\n/).map(line => line.trim()).filter(Boolean);
  if (lines.length !== 1) {
    return { mailbox: null, error: '一次只能指定一条邮箱记录，请只保留一行。' };
  }
  const parts = lines[0].split('----');
  if (parts.length < 4) {
    return { mailbox: null, error: '记录不完整：需要邮箱、邮箱密码、clientId、refreshToken 四段，用四个半角连字符分隔。' };
  }
  const email = parts[0].trim();
  const password = parts[1].trim();
  const clientId = parts[2].trim();
  const refreshToken = parts.slice(3).join('----').trim();
  if (!email || !password || !clientId || !refreshToken) {
    return { mailbox: null, error: '字段不能为空：邮箱、邮箱密码、clientId 和 refreshToken 都必须填写。' };
  }
  if ([password, clientId, refreshToken].some(value => /[\0\r\n]/.test(value))) {
    return { mailbox: null, error: '记录中包含无效字符。' };
  }
  if (!EMAIL_RE.test(email) || email.includes('----')) {
    return { mailbox: null, error: '邮箱地址格式不正确。' };
  }
  return { mailbox: { email, password, clientId, refreshToken }, error: '' };
}
