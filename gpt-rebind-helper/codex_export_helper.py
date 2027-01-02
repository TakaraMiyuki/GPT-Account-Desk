#!/usr/bin/env python3
"""Protocol login + Codex OAuth auth.json export (one account).

Reads a JSON request from stdin:
  email, password, totp_secret, mail_library_path?, proxy?, locale?, timeout?,
  code_timeout?, output_path, preferred_workspace_kind?, preferred_workspace_id?

Writes exactly one JSON line to stdout:
  {"type":"result","ok":true,"email":...,"plan":...,"account_id":...,"output_path":...}
  or {"type":"result","ok":false,"code":...,"message":...}

Exit code 0 on success, 1 otherwise. No tokens are printed.
"""
from __future__ import annotations

import base64
import hashlib
import json
import re
import secrets
import sys
import time
import uuid
from datetime import datetime, timezone
from pathlib import Path
from typing import Any
from urllib.parse import parse_qs, urlencode, urlparse

from curl_cffi import requests as cffi_requests

from engine.chatgpt_ops import token_auth_claims
from engine.protocol_login import (
    preferred_workspace,
    AUTH_ORIGIN,
    EMAIL_OTP_VALIDATE_URL,
    ProtocolError,
    ProtocolSession,
    _follow_authorize,
    _json_of,
    _resolve,
    flow_page_type,
    login_with_password,
    next_hop_url,
)
from rebind_core import (
    _classify_login_error,
    _install_bare_navigation,
    _lookup_current_mailbox,
    _wait_for_code,
)

CODEX_CLIENT_ID = "app_EMoamEEZ73f0CkXaXp7hrann"
CODEX_REDIRECT_URI = "http://localhost:1455/auth/callback"
CODEX_AUTHORIZE_URL = "https://auth.openai.com/oauth/authorize"
CODEX_TOKEN_URL = "https://auth.openai.com/oauth/token"
AUTH_API_BASE = "https://auth.openai.com/api/accounts"


def emit_result(ok: bool, code: str, message: str, **extra: Any) -> int:
    out = {"type": "result", "ok": bool(ok), "code": code, "message": message}
    out.update(extra)
    sys.stdout.write(json.dumps(out, ensure_ascii=False) + "\n")
    sys.stdout.flush()
    return 0 if ok else 1


def decode_jwt(token: str) -> dict[str, Any]:
    seg = token.split(".")[1]
    seg += "=" * (-len(seg) % 4)
    return json.loads(base64.urlsafe_b64decode(seg))


def is_callback(url: str) -> bool:
    return urlparse(url).path.rstrip("/") == "/auth/callback"


def codex_oauth(ps: ProtocolSession, email: str, preferred_kind: str, preferred_workspace_id: str,
                timeout: float) -> dict[str, Any]:
    verifier = base64.urlsafe_b64encode(secrets.token_bytes(64)).decode().rstrip("=")
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).decode().rstrip("=")
    state = base64.urlsafe_b64encode(secrets.token_bytes(24)).decode().rstrip("=")
    params = {
        "response_type": "code",
        "client_id": CODEX_CLIENT_ID,
        "redirect_uri": CODEX_REDIRECT_URI,
        "scope": "openid profile email offline_access",
        "code_challenge": challenge,
        "code_challenge_method": "S256",
        "state": state,
        "id_token_add_organizations": "true",
        "codex_cli_simplified_flow": "true",
    }
    landing, _ = _follow_authorize(ps, CODEX_AUTHORIZE_URL + "?" + urlencode(params), lambda m: None)
    code = ""
    workspace_used = ""
    for _ in range(8):
        path = urlparse(landing).path.lower()
        if is_callback(landing):
            qs = parse_qs(urlparse(landing).query)
            if (qs.get("state") or [""])[0] != state:
                raise ProtocolError("Codex OAuth state 不匹配", code="state_mismatch", retryable=False)
            code = (qs.get("code") or [""])[0]
            break
        if "choose-an-account" in path:
            page = ps.get(landing, headers=ps.navigate_headers(referer="https://chatgpt.com/", same_origin=True), allow_redirects=False)
            body = page.text
            m = re.search(r"authsess_[A-Za-z0-9]+", body)
            if not m:
                raise ProtocolError("choose-an-account 没有 authsess", code="choose_account_failed", retryable=False)
            authsess = m.group(0)
            idx = body.lower().find(email.lower())
            seg = body[max(0, idx - 700): idx + 700] if idx >= 0 else body
            uids = re.findall(r"us_[A-Za-z0-9]+", seg)
            if not uids:
                raise ProtocolError("choose-an-account 没有统一会话 id", code="choose_account_failed", retryable=False)
            uid = uids[-1]
            h = ps.auth_headers(referer=landing)
            h["content-type"] = "application/json"
            tok, so = ps.sentinel_header("authorize_continue")
            h["openai-sentinel-token"] = tok
            if so:
                h["openai-sentinel-so-token"] = so
            resp = ps.post(AUTH_API_BASE + "/session/select", headers=h,
                           data=json.dumps({"session_id": uid, "auth_session_id": authsess}),
                           allow_redirects=False)
            if resp.status_code != 200:
                raise ProtocolError(f"session/select HTTP {resp.status_code}: {resp.text[:160]}",
                                    code="choose_account_failed", retryable=False)
            data = resp.json()
            page_type = flow_page_type(data)
            if page_type == "sign_in_with_chatgpt_codex_consent" or "consent" in page_type:
                sess = data.get("oai-client-auth-session") or {}
                workspaces = sess.get("workspaces") if isinstance(sess, dict) else None
                active = [w for w in (workspaces or []) if isinstance(w, dict) and w.get("id")]
                chosen = None
                if preferred_kind in ("team_only", "team_first"):
                    chosen, picked_team = preferred_workspace(active, preferred_workspace_id, preferred_kind == "team_only")
                    if picked_team:
                        preferred_kind = "team_only"
                if chosen is None and preferred_workspace_id:
                    chosen = next((w for w in active if str(w.get("id")) == preferred_workspace_id), None)
                if chosen is None and preferred_kind:
                    chosen = next(
                        (w for w in active if str(w.get("kind") or w.get("structure") or "").lower() == preferred_kind),
                        None,
                    )
                if chosen is None:
                    chosen = active[0] if active else None
                if not chosen:
                    raise ProtocolError("Codex consent 没有可选 workspace", code="workspace_missing", retryable=False)
                wid = str(chosen.get("id"))
                workspace_used = wid
                wh = ps.auth_headers(referer="https://auth.openai.com/sign-in-with-chatgpt/codex/consent")
                wh["content-type"] = "application/json"
                wr = ps.post(AUTH_API_BASE + "/workspace/select", headers=wh,
                             data=json.dumps({"workspace_id": wid}), allow_redirects=False)
                if wr.status_code != 200:
                    raise ProtocolError(f"workspace/select HTTP {wr.status_code}: {wr.text[:160]}",
                                        code="workspace_select_failed", retryable=False)
                wdata = wr.json()
                nxt = wdata.get("continue_url") or next_hop_url(wdata)
                if not nxt:
                    raise ProtocolError("workspace/select 没有返回下一步", code="workspace_select_failed", retryable=False)
                landing = _resolve(nxt, AUTH_ORIGIN)
                continue
            nxt = data.get("continue_url") or next_hop_url(data)
            if not nxt:
                raise ProtocolError(f"session/select 无下一步（{page_type}）", code="choose_account_failed", retryable=False)
            landing = _resolve(nxt, AUTH_ORIGIN)
            continue
        if "consent" in path:
            raise ProtocolError(f"出现未处理的 consent 页面：{path}", code="consent_required", retryable=False)
        resp = ps.get(landing, headers=ps.navigate_headers(referer="https://chatgpt.com/", same_origin=True), allow_redirects=False)
        loc = str(resp.headers.get("location") or resp.headers.get("Location") or "")
        if resp.status_code in (301, 302, 303, 307, 308) and loc:
            landing = _resolve(loc, AUTH_ORIGIN)
            continue
        raise ProtocolError(f"Codex OAuth 停在意外页面 {resp.status_code} {path}", code="oauth_unexpected_page", retryable=False)
    if not code:
        raise ProtocolError("没有拿到 Codex OAuth 授权码", code="oauth_no_code", retryable=False)

    proxies = {"http": ps.proxy, "https": ps.proxy} if ps.proxy else None
    tr = cffi_requests.post(
        CODEX_TOKEN_URL,
        data={
            "grant_type": "authorization_code",
            "client_id": CODEX_CLIENT_ID,
            "code": code,
            "redirect_uri": CODEX_REDIRECT_URI,
            "code_verifier": verifier,
        },
        headers={"Accept": "application/json", "Content-Type": "application/x-www-form-urlencoded"},
        proxies=proxies,
        impersonate="chrome131",
        timeout=timeout,
    )
    if tr.status_code != 200:
        raise ProtocolError(f"oauth/token HTTP {tr.status_code}: {tr.text[:200]}", code="token_exchange_failed", retryable=False)
    tok = tr.json()
    at = str(tok.get("access_token") or "")
    idt = str(tok.get("id_token") or "")
    rt = str(tok.get("refresh_token") or "")
    if not (at and idt and rt):
        raise ProtocolError("oauth/token 缺少必要 token", code="token_exchange_failed", retryable=False)
    ac = decode_jwt(at)
    ic = decode_jwt(idt)
    auth = ac.get("https://api.openai.com/auth") or {}
    iauth = ic.get("https://api.openai.com/auth") or {}
    account_id = str(auth.get("chatgpt_account_id") or iauth.get("chatgpt_account_id") or "")
    user_id = str(auth.get("chatgpt_user_id") or auth.get("user_id") or iauth.get("chatgpt_user_id") or "")
    if not account_id:
        raise ProtocolError("token 没有 chatgpt_account_id", code="token_exchange_failed", retryable=False)
    if preferred_kind == "team_only":
        plans = {"team", "business", "self_serve_business_prolite", "self_serve_business_usage_based", "enterprise", "edu"}
        if (workspace_used and workspace_used != account_id) or any(
            c.get("chatgpt_account_id") != account_id or c.get("chatgpt_plan_type") not in plans
            for c in (auth, iauth)
        ):
            raise ProtocolError("未确认团队授权", code="team_mismatch", retryable=False)
    doc = {
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": None,
        "tokens": {
            "id_token": idt,
            "access_token": at,
            "refresh_token": rt,
            "oauth_provenance": {"issuer": "https://auth.openai.com", "client_id": CODEX_CLIENT_ID},
            "login_owner_id": user_id,
            "account_id": account_id,
        },
        "last_refresh": datetime.now(timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z"),
    }
    return {"doc": doc, "plan": auth.get("chatgpt_plan_type") or iauth.get("chatgpt_plan_type"),
            "account_id": account_id, "workspace_id": workspace_used}


def main() -> int:
    try:
        req = json.loads(sys.stdin.buffer.read().decode("utf-8-sig"))
    except Exception as exc:
        return emit_result(False, "invalid_request", f"请求 JSON 无效：{exc}")
    email = str(req.get("email") or "").strip()
    password = str(req.get("password") or "")
    totp = str(req.get("totp_secret") or "")
    output_path = str(req.get("output_path") or "").strip()
    if not email or not password or not totp or not output_path:
        return emit_result(False, "invalid_request", "缺少 email / password / totp_secret / output_path")
    proxy = str(req.get("proxy") or "")
    locale = str(req.get("locale") or "en-US")
    timeout = float(req.get("timeout") or 40)
    code_timeout = float(req.get("code_timeout") or 120)
    preferred_kind = str(req.get("preferred_workspace_kind") or "personal").strip().lower()
    preferred_workspace_id = str(req.get("preferred_workspace_id") or "").strip()
    _install_bare_navigation()
    login_box = _lookup_current_mailbox(req, email)

    def handle_login_otp(auth_session: ProtocolSession, _payload: dict[str, Any]) -> dict[str, Any]:
        if login_box is None:
            raise ProtocolError("登录要求邮箱验证码，但当前登录邮箱不在邮箱库中", code="email_otp_unavailable", retryable=False)
        code = _wait_for_code(login_box, time.time(), code_timeout, lambda ev: None)
        if not code:
            raise ProtocolError("没有等到登录邮箱验证码", code="email_otp_timeout", retryable=False)
        try:
            resp = auth_session.post_auth_json(
                EMAIL_OTP_VALIDATE_URL, {"code": code},
                referer=f"{AUTH_ORIGIN}/email-verification", flow="email_otp_validate", step="email-otp/validate")
            return _json_of(resp)
        except Exception as exc:
            raise ProtocolError(f"登录邮箱验证码校验失败：{exc}", code="email_otp_invalid", retryable=False)

    def pick_workspace(workspaces):
        nonlocal preferred_kind, preferred_workspace_id
        chosen, team = preferred_workspace(workspaces, preferred_workspace_id, preferred_kind == "team_only")
        if team:
            preferred_kind = "team_only"
            preferred_workspace_id = str(chosen["id"])
        return chosen

    ps = ProtocolSession(proxy=proxy, timeout=timeout, locale=locale, log=lambda _m: None)
    try:
        res = login_with_password(
            email=email, password=password, totp_secret=totp,
            proxy=proxy, timeout=timeout, locale=locale, log=lambda _m: None, session=ps,
            workspace_picker=pick_workspace if preferred_kind in ("team_only", "team_first") else None,
            stage_cb=lambda _s: None,
            email_otp_handler=handle_login_otp if login_box is not None else None,
        )
    except Exception as exc:  # noqa: BLE001
        if getattr(exc, "code", "") in {"team_missing", "team_ambiguous"}:
            return emit_result(False, exc.code, str(exc))
        err = _classify_login_error(exc)
        return emit_result(False, err.code, str(err))
    session = res.session if isinstance(res.session, dict) else {}
    at = str(session.get("accessToken") or "")
    if not at:
        return emit_result(False, "login_failed", "登录完成但没有 accessToken")
    try:
        oauth = codex_oauth(ps, email, preferred_kind, preferred_workspace_id, timeout)
    except ProtocolError as exc:
        return emit_result(False, getattr(exc, "code", "codex_export_failed"), str(exc))
    except Exception as exc:  # noqa: BLE001
        return emit_result(False, "codex_export_failed", f"{type(exc).__name__}: {str(exc)[:200]}")
    out = Path(output_path)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(oauth["doc"], ensure_ascii=False, indent=2), encoding="utf-8")
    claims = token_auth_claims(at)
    return emit_result(True, "codex_auth_exported", "Codex OAuth 凭证已导出",
                       email=email, plan=oauth["plan"], account_id=oauth["account_id"],
                       workspace_id=oauth["workspace_id"], output_path=str(out))


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except SystemExit:
        raise
    except Exception as exc:  # noqa: BLE001
        raise SystemExit(emit_result(False, "unexpected_error", f"{type(exc).__name__}: {str(exc)[:200]}"))
