import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from engine.protocol_login import ProtocolError  # noqa: E402
from graph_mail import extract_code, parse_mail_library_text  # noqa: E402
from rebind_core import _classify_login_error, rebind_account  # noqa: E402


class HelperTests(unittest.TestCase):
    def test_team_export_selection(self):
        from engine.protocol_login import preferred_workspace
        personal = {"id": "p", "structure": "personal"}
        team = {"id": "t", "kind": "organization"}
        disabled = {"id": "old", "kind": "organization", "disabled": True}
        for choices in ([team, personal], [personal, team, disabled], [team, team]):
            self.assertEqual(preferred_workspace(choices), (team, True))
        self.assertEqual(preferred_workspace([personal]), (personal, False))
        self.assertEqual(preferred_workspace([team, {"id":"x","kind":"team"}], "t"), (team, True))
        self.assertEqual(preferred_workspace([personal, team], "p"), (team, True))
        for choices, reason in [([personal, disabled], "team_missing"),
                                ([team, {"id": "t2", "structure": "business"}], "team_ambiguous")]:
            with self.assertRaises(ProtocolError) as ctx:
                preferred_workspace(choices, require_team=True)
            self.assertEqual(ctx.exception.code, reason)

    def test_automatic_export_prefers_team_over_saved_personal(self):
        import json
        from unittest.mock import Mock, patch
        import codex_export_helper as helper
        personal = {"id":"p", "structure":"personal"}
        team = {"id":"t", "kind":"organization"}
        for choices, target, plan in [([personal, team], "t", "team"),
                                      ([team, personal], "t", "business"),
                                      ([personal], "p", "free"),
                                      ([personal, team], "t", "free")]:
            ps = Mock(proxy="")
            ps.auth_headers.return_value = {}
            ps.sentinel_header.return_value = ("mock", None)
            ps.get.return_value.text = "authsess_mock us_mock"
            session, selection, tokens = (Mock(status_code=200) for _ in range(3))
            session.json.return_value = {"oai-client-auth-session":{"workspaces":choices}}
            ps.post.side_effect = [session, selection]
            def start(ps, url, log):
                state = helper.parse_qs(helper.urlparse(url).query)["state"][0]
                selection.json.return_value = {"continue_url":"http://localhost/auth/callback?code=test&state=" + state}
                return "https://example.invalid/choose-an-account", None
            tokens.json.return_value = dict(access_token="access", id_token="id", refresh_token="refresh")
            claims = {"https://api.openai.com/auth":{"chatgpt_account_id":target,"chatgpt_plan_type":plan}}
            with patch.object(helper, "_follow_authorize", start), patch.object(
                    helper, "flow_page_type", return_value="consent"), patch.object(
                    helper.cffi_requests, "post", return_value=tokens), patch.object(
                    helper, "decode_jwt", return_value=claims):
                if target=="t" and plan=="free":
                    with self.assertRaises(ProtocolError) as ctx:
                        helper.codex_oauth(ps,"example@example.com","team_first","p",1)
                    self.assertEqual(ctx.exception.code,"team_mismatch")
                else:
                    result = helper.codex_oauth(ps,"example@example.com","team_first","p",1)
                    self.assertEqual(result["workspace_id"],target)
                self.assertEqual(json.loads(ps.post.call_args.kwargs["data"])["workspace_id"],target)

    def test_team_export_rejects_personal_callback(self):
        from unittest.mock import Mock, patch
        import codex_export_helper as helper
        def callback(ps, url, log):
            state = helper.parse_qs(helper.urlparse(url).query)["state"][0]
            return "http://localhost/auth/callback?code=mock&state=" + state, None
        response = Mock(status_code=200)
        response.json.return_value = dict(access_token="access", id_token="id", refresh_token="refresh")
        def claims(plan):
            return {"https://api.openai.com/auth": {"chatgpt_account_id": "t", "chatgpt_plan_type": plan}}
        with patch.object(helper, "_follow_authorize", callback), patch.object(
                helper.cffi_requests, "post", return_value=response), patch.object(helper, "decode_jwt") as decode:
            for plan in ("free", "plus", "team"):
                decode.side_effect = [claims(plan), claims("team")]
                if plan == "team":
                    result = helper.codex_oauth(Mock(proxy=""), "test@example.com", "team_only", "", 1)
                    self.assertEqual(result["plan"], "team")
                else:
                    with self.assertRaises(ProtocolError) as ctx:
                        helper.codex_oauth(Mock(proxy=""), "test@example.com", "team_only", "", 1)
                    self.assertEqual(ctx.exception.code, "team_mismatch")

    def test_extract_code_prefers_six_digits(self):
        self.assertEqual(extract_code("你的 OpenAI 验证码为 951479"), "951479")
        self.assertEqual(extract_code("Your verification code is 246810"), "246810")
        self.assertEqual(extract_code("no code here"), "")
        self.assertEqual(extract_code("year 202612 looks like a code"), "")

    def test_parse_mail_library(self):
        text = "卡密导出\n\na---b----pw----cid----rt\nbad line\n"
        rows = parse_mail_library_text(text)
        self.assertEqual(len(rows), 1)
        self.assertEqual(rows[0]["email"], "a---b")
        self.assertEqual(rows[0]["refresh_token"], "rt")

    def test_classify_login_challenge(self):
        err = _classify_login_error(ProtocolError(
            "回调跟随中断：email_otp_verification 未继续跳转", code="callback_interrupted"))
        self.assertEqual(err.code, "login_challenge_required")

    def test_classify_deactivated(self):
        err = _classify_login_error(ProtocolError(
            "mfa/verify 失败 HTTP 403 error=account_deactivated", code="http_403"))
        self.assertEqual(err.code, "account_deactivated")

    def test_classify_start_challenge_failed(self):
        err = _classify_login_error(ProtocolError(
            "mfa/verify 失败 HTTP 400 error=start_login_challenge_failed", code="http_400"))
        self.assertEqual(err.code, "challenge_start_failed")

    def test_missing_request_fields(self):
        events = []
        result = rebind_account({"email": "only@email"}, events.append)
        self.assertFalse(result["ok"])
        self.assertEqual(result["code"], "invalid_request")
        self.assertEqual(events[-1]["type"], "result")


if __name__ == "__main__":
    unittest.main()
