"""Core flow for ChatGPT login-email rebinding (protocol login + change_email API).

High-level flow (all in one process, within the "recent login" window):
  1. pick Hotmail mailbox candidates from the Account Desk mail library (Graph probe)
  2. protocol login: email + password + TOTP  (no browser)
  3. GET  /backend-api/accounts/change_email/eligibility
  4. POST /backend-api/accounts/change_email/begin    {"email": new_email}
  5. read the 6-digit code from the new Hotmail inbox (Microsoft Graph)
  6. POST /backend-api/accounts/change_email/verify   {"email": new_email, "code": code}

Public entry point: ``rebind_account(request: dict, emit: callable) -> dict``.
Expected failures are returned as {"type": "result", "ok": False, "code": ..., ...};
they are not raised to the caller.
"""
from __future__ import annotations

import json
import re
import time
import uuid
from datetime import datetime
from pathlib import Path
from typing import Any, Callable

from engine.chatgpt_ops import token_auth_claims
from engine.protocol_login import (
    AUTH_ORIGIN,
    EMAIL_OTP_VALIDATE_URL,
    ProtocolError,
    ProtocolSession,
    login_with_password,
)
from graph_mail import (
    GraphError,
    HotmailMailbox,
    extract_code,
    parse_mail_library_text,
    read_mail_library,
)

CHATGPT_BASE = "https://chatgpt.com"
ELIG_PATH = "/backend-api/accounts/change_email/eligibility"
BEGIN_PATH = "/backend-api/accounts/change_email/begin"
VERIFY_PATH = "/backend-api/accounts/change_email/verify"
MFA_INFO_PATH = "/backend-api/accounts/mfa_info"
OAI_CLIENT_VERSION = "prod-46437587156517d920436051cb9ab60a95f0503a"
OAI_CLIENT_BUILD = "9723596"

LOGIN_CHALLENGE_CODES = {"callback_interrupted"}


class HelperError(RuntimeError):
    def __init__(self, code: str, message: str):
        super().__init__(message)
        self.code = str(code or "helper_error")


# --------------------------------------------------------------------------- #
# protocol helpers
# --------------------------------------------------------------------------- #

def _install_bare_navigation() -> None:
    """Make ProtocolSession navigation requests use ``Accept: */*``.

    With the stock HTML navigation headers, auth.openai.com answers with a
    Cloudflare challenge (HTTP 403).  A plain ``Accept: */*`` GET returns the
    real 302 so the protocol login can proceed.
    """
    def navigate_headers(self, *, referer: str, same_origin: bool) -> dict:
        del same_origin
        headers = dict(self._common_headers())
        headers["accept"] = "*/*"
        headers["referer"] = referer
        return headers

    ProtocolSession.navigate_headers = navigate_headers  # type: ignore[method-assign]


def _classify_login_error(exc: BaseException) -> HelperError:
    code = str(getattr(exc, "code", "") or "")
    msg = str(exc)
    low = msg.lower()
    if "account_deactivated" in low or "deleted or deactivated" in low:
        return HelperError("account_deactivated", "账号已被停用或删除（account_deactivated）")
    if code == "email_otp_unavailable":
        return HelperError("login_challenge_required",
                           "登录要求邮箱验证码，但当前登录邮箱不在邮箱库中或不是可读的 Hotmail/Outlook")
    if code == "email_otp_timeout":
        return HelperError("login_challenge_timeout",
                           "登录要求邮箱验证码，但在当前登录邮箱没有等到验证码")
    if code == "email_otp_invalid":
        return HelperError("login_challenge_invalid", f"登录邮箱验证码校验未通过：{msg[:160]}")
    if code in LOGIN_CHALLENGE_CODES and ("email_otp_verification" in low or "email-verification" in low):
        return HelperError("login_challenge_required",
                           "登录时服务器要求邮箱验证码（email_otp_verification / login_challenge），未继续")
    if "start_login_challenge_failed" in low:
        return HelperError("challenge_start_failed",
                           "服务器暂时无法发起登录挑战（start_login_challenge_failed），可能被临时限流，稍后再试")
    if code == "challenge_blocked":
        return HelperError("challenge_blocked", "被 Cloudflare 拦截（HTTP 403），请换代理/出口后重试")
    if code == "rate_limited":
        return HelperError("rate_limited", "触发 OpenAI 频率限制（429），请稍后再试")
    if code == "password_incorrect":
        return HelperError("invalid_credentials", "邮箱或密码错误")
    if code == "totp_invalid":
        return HelperError("totp_invalid", "TOTP 验证码生成失败，请检查 2FA 密钥")
    if code == "totp_factor_missing":
        return HelperError("totp_factor_missing", "账号要求 2FA，但登录响应没有 TOTP factor id")
    if code == "phone_required":
        return HelperError("phone_required", "账号要求手机号验证，协议流程无法继续")
    if code == "password_flow_unavailable":
        return HelperError("password_channel_unavailable", "该账号只提供邮箱验证码登录，没有密码通道")
    if code == "proxy_error":
        return HelperError("proxy_error", f"网络/代理请求失败：{msg[:160]}")
    return HelperError("login_failed", f"协议登录失败：{msg[:200]}")


def _api(ps: ProtocolSession, access_token: str, account_id: str, method: str, path: str,
         body: dict[str, Any] | None = None) -> tuple[int, dict[str, Any], str]:
    headers = {
        "authorization": f"Bearer {access_token}",
        "accept": "*/*",
        "referer": CHATGPT_BASE + "/",
        "origin": CHATGPT_BASE,
        "oai-device-id": ps.device_id,
        "oai-session-id": str(uuid.uuid4()),
        "oai-client-version": OAI_CLIENT_VERSION,
        "oai-client-build-number": OAI_CLIENT_BUILD,
        "oai-language": "zh-CN",
        "x-openai-target-path": path,
        "x-openai-target-route": path,
        "chatgpt-account-id": account_id,
        "content-type": "application/json",
    }
    try:
        resp = ps.request(method, CHATGPT_BASE + path, headers=headers,
                          data=json.dumps(body) if body is not None else None)
    except Exception as exc:  # noqa: BLE001
        raise HelperError("proxy_error", f"接口请求失败：{exc}") from exc
    status = int(getattr(resp, "status_code", 0) or 0)
    raw = str(getattr(resp, "text", "") or "")
    try:
        data = resp.json()
    except Exception:
        data = {}
    if not isinstance(data, dict):
        data = {}
    return status, data, raw


def _api_error(status: int, data: dict[str, Any], raw: str, *, action: str) -> HelperError:
    detail = ""
    for key in ("detail", "message", "error", "code"):
        val = data.get(key) if isinstance(data, dict) else None
        if isinstance(val, dict):
            val = val.get("message") or val.get("code")
        if isinstance(val, str) and val.strip():
            detail = val.strip()[:200]
            break
    low = (raw or "").lower()
    if status == 401 or "reauth_required" in low or "recent login required" in low:
        return HelperError("reauth_required", "登录态不是“近期登录”，请重新执行本流程（先协议登录再立即换绑）")
    if status == 403 and ("暂缓 24 小时" in raw or ("24 小时" in raw and "电子邮箱" in raw)):
        match = re.search(r"param['\"]?\s*[:=]\s*['\"]?(\d{13})", raw)
        if match:
            try:
                unlock = datetime.fromtimestamp(int(match.group(1)) / 1000).strftime("%Y-%m-%d %H:%M")
                return HelperError("cooldown_24h", f"OpenAI 暂缓本次邮箱更改 24 小时（安全冷却），预计 {unlock} 后可重试")
            except Exception:
                pass
        return HelperError("cooldown_24h", "OpenAI 暂缓本次邮箱更改 24 小时（安全冷却），请明天再试")
    if "email_already_linked" in low or "already linked" in low or "already_linked" in low:
        return HelperError("email_already_linked", "新邮箱已绑定其他 OpenAI 账号")
    if "ineligible" in low or "not eligible" in low:
        return HelperError("not_eligible", "账号当前不可换绑邮箱" + (f"：{detail}" if detail else ""))
    if status == 429:
        return HelperError("rate_limited", "触发频率限制（429），请稍后再试")
    return HelperError("api_failed", f"{action}失败（HTTP {status}）：{detail or raw[:200]}")


def _api_retry(ps: ProtocolSession, access_token: str, account_id: str, method: str, path: str,
               body: dict[str, Any] | None = None, attempts: int = 3) -> tuple[int, dict[str, Any], str]:
    """Retry only safe GETs on transient transport failures."""
    last: HelperError | None = None
    for attempt in range(attempts):
        try:
            return _api(ps, access_token, account_id, method, path, body)
        except HelperError as exc:
            last = exc
            if exc.code != "proxy_error" or attempt >= attempts - 1:
                raise
            time.sleep((1.5, 3.0)[attempt])
    raise last or HelperError("proxy_error", "接口请求失败")


# --------------------------------------------------------------------------- #
# mailbox candidates
# --------------------------------------------------------------------------- #

def _mailboxes_from_request(req: dict[str, Any], emit: Callable[[dict], None]) -> list[tuple[dict, HotmailMailbox]]:
    """Return validated (row, mailbox) candidates.

    Either ``new_mailbox`` (single, dict or library line) or ``mail_library_path`` /
    ``mail_library`` (list of library lines or dicts) is used.
    With a library, mailboxes with recent OpenAI mails are skipped and each
    mailbox's inbox is probed once to confirm it is readable.
    """
    max_try = int(req.get("mail_library_max_try") or 12)
    allow_history = bool(req.get("allow_mailbox_with_openai_history", False))
    prechecked = req.get("new_mailboxes")
    if isinstance(prechecked, list) and prechecked:
        candidates: list[tuple[dict, HotmailMailbox]] = []
        for item in prechecked:
            if isinstance(item, str):
                parsed = parse_mail_library_text(item)
                row = parsed[0] if parsed else None
            elif isinstance(item, dict):
                row = {
                    "email": str(item.get("email") or ""),
                    "password": str(item.get("password") or ""),
                    "client_id": str(item.get("client_id") or ""),
                    "refresh_token": str(item.get("refresh_token") or ""),
                }
            else:
                row = None
            if not row or not row.get("email") or not row.get("client_id") or not row.get("refresh_token"):
                continue
            box = HotmailMailbox.from_row(row)
            candidates.append((row, box))
            emit({"type": "mailbox_ready", "email": row["email"], "messages": 0, "prechecked": True})
            if len(candidates) >= max_try:
                break
        emit({"type": "mail_candidates", "count": len(candidates), "scanned": len(prechecked)})
        if not candidates:
            raise HelperError("no_available_mailbox", "账号簿预检的候选邮箱列表为空")
        return candidates

    nm = req.get("new_mailbox")
    if nm:
        if isinstance(nm, str):
            rows = parse_mail_library_text(nm)
            if not rows:
                raise HelperError("invalid_request", "new_mailbox 行格式错误")
            row = rows[0]
        elif isinstance(nm, dict):
            row = {
                "email": str(nm.get("email") or ""),
                "password": str(nm.get("password") or ""),
                "client_id": str(nm.get("client_id") or ""),
                "refresh_token": str(nm.get("refresh_token") or ""),
            }
        else:
            raise HelperError("invalid_request", "new_mailbox 类型错误")
        if not all(str(row.get(key) or "").strip() for key in ("email", "password", "client_id", "refresh_token")):
            raise HelperError("invalid_request", "new_mailbox 缺少必要字段")
        box = HotmailMailbox.from_row(row)
        try:
            info = box.probe(15)
            owned = box.verify_ownership()
        except GraphError as exc:
            raise HelperError("new_mailbox_unusable", f"新邮箱取件失败：{exc}") from exc
        if not owned:
            raise HelperError("mailbox_mismatch", "邮箱凭据与指定地址不一致")
        emit({"type": "mailbox_ready", "email": row["email"], "messages": len(info["messages"])})
        return [(row, box)]

    path = str(req.get("mail_library_path") or "").strip()
    if path:
        try:
            rows = read_mail_library(path)
        except Exception as exc:  # noqa: BLE001
            raise HelperError("invalid_request", f"读取邮箱库失败：{exc}") from exc
    elif isinstance(req.get("mail_library"), list):
        rows = []
        for item in req["mail_library"]:
            if isinstance(item, str):
                rows.extend(parse_mail_library_text(item))
            elif isinstance(item, dict):
                rows.append({
                    "email": str(item.get("email") or ""),
                    "password": str(item.get("password") or ""),
                    "client_id": str(item.get("client_id") or ""),
                    "refresh_token": str(item.get("refresh_token") or ""),
                })
    else:
        raise HelperError("invalid_request", "既没有 new_mailbox，也没有 mail_library_path / mail_library")

    candidates: list[tuple[dict, HotmailMailbox]] = []
    scanned = 0
    for row in rows:
        if len(candidates) >= max_try:
            break
        if not row.get("email") or not row.get("client_id") or not row.get("refresh_token"):
            continue
        scanned += 1
        box = HotmailMailbox.from_row(row)
        try:
            info = box.probe(15)
        except GraphError:
            continue
        if str(info.get("address") or "").lower() != str(row["email"]).lower():
            # the OAuth token belongs to another mailbox
            continue
        if info["openai_hits"] > 0 and not allow_history:
            continue
        candidates.append((row, box))
        emit({"type": "mailbox_ready", "email": row["email"], "messages": len(info["messages"])})
    emit({"type": "mail_candidates", "count": len(candidates), "scanned": scanned})
    if not candidates:
        raise HelperError("no_candidate_mailbox", "邮箱库中没有可用且近期无 OpenAI 记录的新邮箱")
    return candidates


def _lookup_current_mailbox(req: dict[str, Any], email: str) -> HotmailMailbox | None:
    """Find readable Hotmail/Outlook credentials for the account's current email.

    Used only when OpenAI asks for a login e-mail OTP after password + TOTP.
    When the current email is iCloud or not present in the library, return None.
    """
    target = str(email or "").strip().lower()
    rows: list[dict[str, Any]] = []
    nm = req.get("new_mailbox")
    if isinstance(nm, str):
        rows.extend(parse_mail_library_text(nm))
    elif isinstance(nm, dict):
        rows.append({
            "email": str(nm.get("email") or ""),
            "password": str(nm.get("password") or ""),
            "client_id": str(nm.get("client_id") or ""),
            "refresh_token": str(nm.get("refresh_token") or ""),
        })
    path = str(req.get("mail_library_path") or "").strip()
    if path:
        try:
            rows.extend(read_mail_library(path))
        except Exception:
            pass
    elif isinstance(req.get("mail_library"), list):
        for item in req["mail_library"]:
            if isinstance(item, str):
                rows.extend(parse_mail_library_text(item))
            elif isinstance(item, dict):
                rows.append({
                    "email": str(item.get("email") or ""),
                    "password": str(item.get("password") or ""),
                    "client_id": str(item.get("client_id") or ""),
                    "refresh_token": str(item.get("refresh_token") or ""),
                })
    for row in rows:
        if str(row.get("email") or "").strip().lower() != target:
            continue
        if not row.get("client_id") or not row.get("refresh_token"):
            continue
        box = HotmailMailbox.from_row(row)
        try:
            info = box.probe(5)
        except GraphError:
            return None
        if str(info.get("address") or "").strip().lower() != target:
            return None
        return box
    return None


def _save_web_session(path: str, email: str, session: dict[str, Any],
                      session_token: str, ps: ProtocolSession) -> None:
    """Persist a freshly obtained ChatGPT web session for a later one-click login."""
    cookies: list[dict[str, str]] = []
    try:
        for c in ps.session.cookies.jar:
            cookies.append({
                "name": str(c.name),
                "value": str(c.value),
                "domain": str(c.domain),
                "path": str(c.path),
            })
    except Exception:
        pass
    out = {
        "version": 1,
        "saved_at": time.time(),
        "email": email,
        "session": session,
        "session_token": session_token,
        "cookies": cookies,
    }
    target = Path(path)
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(json.dumps(out, ensure_ascii=False, indent=1), encoding="utf-8")


def _wait_for_code(box: HotmailMailbox, t0: float, timeout: float,
                   emit: Callable[[dict], None]) -> str:
    deadline = time.time() + max(5.0, timeout)
    while time.time() < deadline:
        try:
            msgs = box.list_messages(10)
        except GraphError as exc:
            emit({"type": "log", "message": f"收件箱轮询失败：{exc}"})
            time.sleep(3)
            continue
        for m in msgs:
            rd = str(m.get("receivedDateTime") or "")
            try:
                ts = datetime.fromisoformat(rd.replace("Z", "+00:00")).timestamp()
            except Exception:
                ts = 0.0
            if ts and ts < t0 - 20:
                continue  # old mail
            subj = str(m.get("subject") or "")
            frm = (((m.get("from") or {}).get("emailAddress") or {}).get("address") or "")
            preview = str(m.get("bodyPreview") or "")
            text = f"{subj}\n{preview}"
            code = extract_code(text)
            if not code:
                low = f"{frm} {subj}".lower()
                if any(k in low for k in ("openai", "chatgpt", "verify", "verification", "验证", "code")):
                    try:
                        code = extract_code(box.get_body(str(m.get("id") or "")))
                    except GraphError:
                        code = ""
            if code:
                emit({"type": "code_found", "from": frm[:60], "subject": subj[:80]})
                return code
        time.sleep(2)
    return ""


# --------------------------------------------------------------------------- #
# main entry
# --------------------------------------------------------------------------- #

def rebind_account(request: dict[str, Any], emit: Callable[[dict], None] | None = None) -> dict[str, Any]:
    """Run the full rebind flow.  Never raises for expected failures."""
    events: list[dict] = []

    def send(ev: dict) -> None:
        events.append(ev)
        if emit is not None:
            try:
                emit(ev)
            except Exception:
                pass

    def finish(ok: bool, code: str, message: str, **extra: Any) -> dict[str, Any]:
        out: dict[str, Any] = {"type": "result", "ok": bool(ok), "code": code, "message": message}
        out.update(extra)
        send(out)
        return out

    def login_stage(name: str) -> None:
        send({"type": "login_stage", "stage": str(name)})

    if not isinstance(request, dict):
        return finish(False, "invalid_request", "request 必须是 JSON 对象")
    old_email = str(request.get("email") or "").strip()
    password = str(request.get("password") or "")
    totp_secret = str(request.get("totp_secret") or "")
    if not old_email or "@" not in old_email or not password or not totp_secret:
        return finish(False, "invalid_request", "缺少 email / password / totp_secret")
    proxy = str(request.get("proxy") or "").strip()
    locale = str(request.get("locale") or "en-US").strip() or "en-US"
    timeout = float(request.get("timeout") or 40)
    code_timeout = float(request.get("code_timeout") or 120)
    session_save_path = str(request.get("save_session_path") or "").strip()
    if session_save_path:
        try:
            Path(session_save_path).unlink(missing_ok=True)
        except Exception:
            pass

    # 1) mailbox candidates (before login; validation only)
    send({"type": "stage", "stage": "prepare_mailboxes"})
    try:
        candidates = _mailboxes_from_request(request, send)
    except HelperError as exc:
        return finish(False, exc.code, str(exc))

    # 2) protocol login (fresh, to satisfy "Recent login required")
    send({"type": "stage", "stage": "login"})
    _install_bare_navigation()
    login_box = _lookup_current_mailbox(request, old_email)

    def handle_login_email_otp(auth_session: ProtocolSession, _payload: dict[str, Any]) -> dict[str, Any]:
        """Read the login OTP from the current mailbox and validate it in-session."""
        if login_box is None:
            raise ProtocolError(
                "登录要求邮箱验证码，但当前登录邮箱不在邮箱库中或无法读取",
                code="email_otp_unavailable", retryable=False,
            )
        send({"type": "log",
              "message": f"登录要求邮箱验证码，正在读取当前登录邮箱 {old_email} 的收件箱…"})
        code = _wait_for_code(login_box, time.time(), code_timeout, send)
        if not code:
            raise ProtocolError(
                f"{int(code_timeout)} 秒内没有在当前登录邮箱收到登录验证码",
                code="email_otp_timeout", retryable=False,
            )
        try:
            resp = auth_session.post_auth_json(
                EMAIL_OTP_VALIDATE_URL,
                {"code": code},
                referer=f"{AUTH_ORIGIN}/email-verification",
                flow="email_otp_validate",
                step="email-otp/validate",
            )
        except Exception as exc:  # noqa: BLE001
            raise ProtocolError(f"登录邮箱验证码校验失败：{exc}", code="email_otp_invalid",
                                retryable=False) from exc
        try:
            data = resp.json()
        except Exception:
            data = {}
        if not isinstance(data, dict) or not data:
            raise ProtocolError("登录邮箱验证码校验后服务器没有返回下一步",
                                code="email_otp_invalid", retryable=False)
        send({"type": "log", "message": "登录邮箱验证码已通过，继续完成授权回调…"})
        return data

    login_otp_handler = handle_login_email_otp if login_box is not None else None
    t_login = time.time()
    ps = ProtocolSession(proxy=proxy, timeout=timeout, locale=locale, log=lambda _m: None)
    result = None
    for attempt in range(2):
        if attempt:
            ps = ProtocolSession(proxy=proxy, timeout=timeout, locale=locale, log=lambda _m: None)
        try:
            result = login_with_password(
                email=old_email, password=password, totp_secret=totp_secret,
                proxy=proxy, timeout=timeout, locale=locale, log=lambda _m: None, session=ps,
                stage_cb=login_stage,
                email_otp_handler=login_otp_handler,
            )
            break
        except Exception as exc:  # noqa: BLE001
            err = _classify_login_error(exc)
            # Only transient transport / Cloudflare / stale-session errors are
            # retried; real challenges, deactivated accounts and rate limits are
            # never retried in a loop.
            if attempt == 0 and err.code in {"proxy_error", "challenge_blocked", "invalid_state", "login_failed"}:
                send({"type": "log",
                      "message": f"协议登录遇到 {err.code}，1.5 秒后重建会话重试（2/2）…"})
                time.sleep(1.5)
                continue
            return finish(False, err.code, str(err))
    if result is None:
        return finish(False, "login_failed", "协议登录重试后仍未成功")
    session = result.session if isinstance(result.session, dict) else {}
    access_token = str(session.get("accessToken") or "")
    if not access_token:
        return finish(False, "login_failed", "登录完成但没有 accessToken")
    claims = token_auth_claims(access_token)
    account_id = str(claims.get("chatgpt_account_id") or "")
    if session_save_path:
        try:
            _save_web_session(session_save_path, old_email, session,
                              str(result.session_token or ""), ps)
            send({"type": "session_saved", "path": session_save_path})
        except Exception as exc:
            send({"type": "log", "message": f"保存登录会话失败：{type(exc).__name__}: {exc}"})
    send({"type": "login_ok", "seconds": round(time.time() - t_login, 1),
          "plan": claims.get("chatgpt_plan_type") or ""})

    # 3) eligibility
    send({"type": "stage", "stage": "eligibility"})
    try:
        status, data, raw = _api_retry(ps, access_token, account_id, "GET", ELIG_PATH)
    except HelperError as exc:
        return finish(False, exc.code, str(exc))
    if status != 200:
        err = _api_error(status, data, raw, action="查询换绑资格")
        return finish(False, err.code, str(err))
    if data.get("eligible") is not True:
        etype = str(data.get("eligibility_type") or "unknown")
        return finish(False, "not_eligible", f"账号当前不可换绑邮箱（eligibility_type={etype}）",
                      eligibility_type=etype)

    # 3b) mfa_info is the same safety check the official settings page performs
    # before starting a change; a failure here means the fresh session is not
    # fully valid, so stop before sending any code to a new mailbox.
    try:
        status, data, raw = _api_retry(ps, access_token, account_id, "GET", MFA_INFO_PATH)
    except HelperError as exc:
        return finish(False, exc.code, str(exc))
    if status != 200:
        err = _api_error(status, data, raw, action="检查账号安全设置")
        return finish(False, err.code, f"检查账号安全设置失败：{err}")

    # 4) begin against candidates until one is accepted
    explicit_target = bool(request.get("new_mailbox"))
    chosen: tuple[dict, HotmailMailbox] | None = None
    t_begin = 0.0
    for idx, (row, box) in enumerate(candidates):
        target = str(row.get("email") or "").strip()
        send({"type": "stage", "stage": "begin", "new_email": target})
        try:
            status, data, raw = _api(ps, access_token, account_id, "POST", BEGIN_PATH, {"email": target})
        except HelperError as exc:
            return finish(False, exc.code, str(exc))
        if status == 200 and isinstance(data, dict) and data.get("success", True) is not False:
            chosen = (row, box)
            t_begin = time.time()
            send({"type": "begin_ok", "new_email": target})
            break
        low = (raw or "").lower()
        if "email_already_linked" in low or "already linked" in low or "already_linked" in low:
            send({"type": "mailbox_rejected", "new_email": target, "reason": "email_already_linked"})
            if explicit_target:
                return finish(False, "email_already_linked", "新邮箱已绑定其他 OpenAI 账号（email_already_linked）")
            continue
        err = _api_error(status, data, raw, action="发送新邮箱验证码")
        return finish(False, err.code, str(err))
    if chosen is None:
        return finish(False, "no_available_mailbox", "候选新邮箱都已被占用（email_already_linked）")

    row, box = chosen
    target = str(row.get("email") or "").strip()

    # 5) read code from the new mailbox
    send({"type": "stage", "stage": "waiting_code", "new_email": target})
    code = _wait_for_code(box, t_begin, code_timeout, send)
    if not code:
        return finish(False, "code_timeout", f"{int(code_timeout)} 秒内没有在新邮箱收到验证码")

    # 6) verify
    send({"type": "stage", "stage": "verify"})
    try:
        status, data, raw = _api(ps, access_token, account_id, "POST", VERIFY_PATH,
                                 {"email": target, "code": code})
    except HelperError as exc:
        return finish(False, exc.code, str(exc))
    if status != 200 or (isinstance(data, dict) and data.get("success") is False):
        err = _api_error(status, data, raw, action="验证码校验")
        return finish(False, err.code, str(err))

    extra: dict[str, Any] = {
        "old_email": old_email,
        "new_email": target,
        "password_unchanged": True,
        "totp_unchanged": True,
        "mailbox_index": row.get("index"),
    }
    if box.refresh_token_rotated:
        extra["mailbox_refresh_token_rotated"] = True
        extra["mailbox_refresh_token"] = box.refresh_token
    if session_save_path:
        # A successful rebind logs out every web session; the saved file must
        # not be mistaken for a usable one-click login afterwards.
        try:
            Path(session_save_path).unlink(missing_ok=True)
        except Exception:
            pass
    return finish(True, "rebound", "换绑成功：登录邮箱已更新，密码与 2FA 不变", **extra)
