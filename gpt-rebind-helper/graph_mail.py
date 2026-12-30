"""Hotmail / Outlook mailbox reader via Microsoft Graph (stdlib only).

Mail library row format used by Account Desk:
    email----password----clientId----refreshToken
"""
from __future__ import annotations

import json
import re
import time
import urllib.error
import urllib.parse
import urllib.request
from typing import Any

TOKEN_URL = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token"
GRAPH = "https://graph.microsoft.com/v1.0"
GRAPH_SCOPE = "https://graph.microsoft.com/.default"


class GraphError(RuntimeError):
    def __init__(self, message: str, *, code: str = "graph_error"):
        super().__init__(message)
        self.code = code


def extract_code(text: str) -> str:
    """Return the first 6-digit code found in text (skips 19xx/20xx)."""
    t = re.sub(r"<[^>]+>", " ", str(text or ""))
    for code in re.findall(r"(?<!\d)(\d{6})(?!\d)", t):
        if code.startswith(("19", "20")):
            continue
        return code
    return ""


def parse_mail_library_text(text: str) -> list[dict[str, Any]]:
    """Parse ``email----password----clientId----refreshToken`` lines.

    Lines without four ``----`` separated fields (e.g. a title line) are skipped.
    """
    rows: list[dict[str, Any]] = []
    for raw in str(text or "").lstrip("\ufeff").splitlines():
        line = raw.strip()
        if not line or "----" not in line:
            continue
        parts = line.split("----")
        if len(parts) < 4:
            continue
        email, password, client_id, refresh_token = (p.strip() for p in parts[:4])
        if not email or not client_id or not refresh_token:
            continue
        rows.append({
            "email": email,
            "password": password,
            "client_id": client_id,
            "refresh_token": refresh_token,
        })
    return rows


def read_mail_library(path: str) -> list[dict[str, Any]]:
    with open(path, "r", encoding="utf-8-sig") as fh:
        return parse_mail_library_text(fh.read())


class HotmailMailbox:
    """One OAuth mailbox; caches its Graph access token in memory."""

    def __init__(self, email: str, password: str = "", client_id: str = "", refresh_token: str = ""):
        self.email = str(email or "").strip()
        self.password = str(password or "")
        self.client_id = str(client_id or "").strip()
        self.refresh_token = str(refresh_token or "").strip()
        self.refresh_token_rotated = False
        self._access = ""
        self._access_exp = 0.0

    @classmethod
    def from_row(cls, row: dict[str, Any]) -> "HotmailMailbox":
        return cls(row.get("email", ""), row.get("password", ""), row.get("client_id", ""), row.get("refresh_token", ""))

    def access_token(self, *, force: bool = False) -> str:
        if self._access and not force and time.time() + 60 < self._access_exp:
            return self._access
        if not self.client_id or not self.refresh_token:
            raise GraphError("missing client_id/refresh_token", code="graph_credentials")
        body = urllib.parse.urlencode({
            "client_id": self.client_id,
            "grant_type": "refresh_token",
            "refresh_token": self.refresh_token,
            "scope": GRAPH_SCOPE,
        }).encode()
        req = urllib.request.Request(TOKEN_URL, data=body, headers={
            "Content-Type": "application/x-www-form-urlencoded",
            "Accept": "application/json",
        })
        try:
            with urllib.request.urlopen(req, timeout=25) as resp:
                data = json.loads(resp.read().decode("utf-8", "replace"))
        except urllib.error.HTTPError as exc:
            try:
                err = json.loads(exc.read().decode("utf-8", "replace"))
                msg = f"{err.get('error')}: {str(err.get('error_description') or '')[:120]}"
            except Exception:
                msg = f"HTTP {exc.code}"
            raise GraphError(f"microsoft token failed: {msg}", code="graph_token_failed") from exc
        except Exception as exc:  # noqa: BLE001
            raise GraphError(f"microsoft token transport error: {exc}", code="graph_transport") from exc
        token = str(data.get("access_token") or "")
        if not token:
            raise GraphError("microsoft token response missing access_token", code="graph_token_failed")
        new_rt = str(data.get("refresh_token") or "").strip()
        if new_rt and new_rt != self.refresh_token:
            self.refresh_token = new_rt
            self.refresh_token_rotated = True
        self._access = token
        self._access_exp = time.time() + float(data.get("expires_in") or 3600)
        return token

    def _get_json(self, url: str) -> dict[str, Any]:
        token = self.access_token()
        req = urllib.request.Request(url, headers={"Authorization": f"Bearer {token}", "Accept": "application/json"})
        try:
            with urllib.request.urlopen(req, timeout=25) as resp:
                data = json.loads(resp.read().decode("utf-8", "replace"))
        except urllib.error.HTTPError as exc:
            if exc.code == 401:
                # maybe token expired early: refresh once
                token = self.access_token(force=True)
                req = urllib.request.Request(url, headers={"Authorization": f"Bearer {token}", "Accept": "application/json"})
                try:
                    with urllib.request.urlopen(req, timeout=25) as resp:
                        data = json.loads(resp.read().decode("utf-8", "replace"))
                except urllib.error.HTTPError as exc2:
                    raise GraphError(f"graph HTTP {exc2.code}", code="graph_http") from exc2
            else:
                raise GraphError(f"graph HTTP {exc.code}", code="graph_http") from exc
        except Exception as exc:  # noqa: BLE001
            raise GraphError(f"graph transport error: {exc}", code="graph_transport") from exc
        return data if isinstance(data, dict) else {}

    def list_messages(self, top: int = 15) -> list[dict[str, Any]]:
        url = (
            f"{GRAPH}/me/mailFolders/inbox/messages?$top={int(top)}"
            "&$select=id,subject,receivedDateTime,from,bodyPreview"
            "&$orderby=receivedDateTime%20desc"
        )
        data = self._get_json(url)
        items = data.get("value")
        return items if isinstance(items, list) else []

    def get_body(self, message_id: str) -> str:
        mid = urllib.parse.quote(str(message_id or ""))
        data = self._get_json(f"{GRAPH}/me/messages/{mid}?$select=subject,body,receivedDateTime,from")
        body = data.get("body") or {}
        return str(body.get("content") or "") if isinstance(body, dict) else ""

    def probe(self, top: int = 15) -> dict[str, Any]:
        """Read inbox once; returns address + messages + count of OpenAI-looking mails."""
        url = (
            f"{GRAPH}/me/mailFolders/inbox/messages?$top={int(top)}"
            "&$select=id,subject,receivedDateTime,from,bodyPreview"
            "&$orderby=receivedDateTime%20desc"
        )
        data = self._get_json(url)
        items = data.get("value") if isinstance(data.get("value"), list) else []
        ctx = str(data.get("@odata.context") or "")
        m = re.search(r"users\('([^']+)'\)", ctx)
        address = urllib.parse.unquote(m.group(1)) if m else self.email
        hits = 0
        for msg in items:
            frm = (((msg.get("from") or {}).get("emailAddress") or {}).get("address") or "").lower()
            subj = str(msg.get("subject") or "").lower()
            if "openai" in frm or "chatgpt" in frm or "openai" in subj or "chatgpt" in subj:
                hits += 1
        return {"address": address, "messages": items, "openai_hits": hits}

    def _inbox_folder_id(self, user: str | None = None) -> str:
        base = GRAPH if user is None else f"{GRAPH}/users/{urllib.parse.quote(user, safe='')}"
        data = self._get_json(f"{base}/mailFolders/inbox?$select=id")
        return str(data.get("id") or "")

    def verify_ownership(self) -> bool:
        """Confirm this token's mailbox really is ``self.email``.

        Read the profile first (mail / UPN / proxyAddresses). Mail.Read may not
        expose the profile, in which case compare the own inbox folder id with
        the inbox selected by this address — the same check the desktop client
        performs before it accepts a mailbox line.
        """
        target = self.email.strip().lower()
        if not target:
            return False
        try:
            data = self._get_json(
                f"{GRAPH}/me?$select=mail,userPrincipalName,proxyAddresses"
            )
        except GraphError as exc:
            if "HTTP 401" in str(exc) or "HTTP 403" in str(exc):
                data = {}
            else:
                raise
        names: list[str] = []
        if isinstance(data, dict):
            for key in ("mail", "userPrincipalName"):
                value = data.get(key)
                if isinstance(value, str) and value.strip():
                    names.append(value.strip().lower())
            proxy = data.get("proxyAddresses")
            if isinstance(proxy, list):
                for entry in proxy:
                    if isinstance(entry, str) and ":" in entry:
                        value = entry.split(":", 1)[1].strip().lower()
                        if value:
                            names.append(value)
        if names:
            return target in names
        own = self._inbox_folder_id()
        selected = self._inbox_folder_id(self.email)
        return bool(own) and own == selected
