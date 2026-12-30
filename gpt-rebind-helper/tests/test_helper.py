import sys
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from engine.protocol_login import ProtocolError  # noqa: E402
from graph_mail import GraphError, HotmailMailbox
from graph_mail import extract_code, parse_mail_library_text  # noqa: E402
from rebind_core import HelperError, _classify_login_error, _mailboxes_from_request, rebind_account  # noqa: E402


class HelperTests(unittest.TestCase):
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

    def test_explicit_mailbox_reads_only_that_record(self):
        events = []
        row = {"email": "one@example.org", "password": "pw", "client_id": "cid", "refresh_token": "rt"}
        with mock.patch("rebind_core.HotmailMailbox.from_row") as from_row:
            box = mock.Mock()
            box.probe.return_value = {"address": "one@example.org", "messages": [{}], "openai_hits": 3}
            box.verify_ownership.return_value = True
            from_row.return_value = box
            candidates = _mailboxes_from_request({"new_mailbox": row}, events.append)
        self.assertEqual(len(candidates), 1)
        self.assertEqual(candidates[0][0]["email"], "one@example.org")
        self.assertEqual([event["type"] for event in events], ["mailbox_ready"])
        box.probe.assert_called_once_with(15)

    def test_explicit_mailbox_rejects_foreign_credentials(self):
        row = {"email": "one@example.org", "password": "pw", "client_id": "cid", "refresh_token": "rt"}
        with mock.patch("rebind_core.HotmailMailbox.from_row") as from_row:
            box = mock.Mock()
            box.probe.return_value = {"address": "other@example.org", "messages": [], "openai_hits": 0}
            box.verify_ownership.return_value = False
            from_row.return_value = box
            with self.assertRaises(HelperError) as ctx:
                _mailboxes_from_request({"new_mailbox": row}, lambda event: None)
        self.assertEqual(ctx.exception.code, "mailbox_mismatch")
        self.assertNotIn("rt", str(ctx.exception))

    def test_explicit_mailbox_requires_all_four_fields(self):
        row = {"email": "one@example.org", "password": "", "client_id": "cid", "refresh_token": "rt"}
        with self.assertRaises(HelperError) as ctx:
            _mailboxes_from_request({"new_mailbox": row}, lambda event: None)
        self.assertEqual(ctx.exception.code, "invalid_request")

    def test_explicit_mailbox_already_linked_stops_without_fallback(self):
        import rebind_core as core

        row = {"email": "one@example.org", "password": "pw", "client_id": "cid", "refresh_token": "rt"}
        box = mock.Mock()
        box.refresh_token_rotated = False
        begin_calls = []

        def fake_api(_ps, _token, _account_id, _method, path, body=None):
            if path.endswith("/eligibility"):
                return 200, {"eligible": True}, ""
            if path.endswith("/mfa_info"):
                return 200, {}, ""
            if path.endswith("/begin"):
                begin_calls.append(body)
                return 400, {"detail": "email_already_linked"}, '{"detail":"email_already_linked"}'
            raise AssertionError(path)

        login_result = mock.Mock()
        login_result.session = {"accessToken": "token"}
        login_result.session_token = "session-token"
        events = []
        with mock.patch.object(core, "_mailboxes_from_request", return_value=[(row, box)]), \
                mock.patch.object(core, "_lookup_current_mailbox", return_value=None), \
                mock.patch.object(core, "ProtocolSession", return_value=mock.Mock()), \
                mock.patch.object(core, "login_with_password", return_value=login_result), \
                mock.patch.object(core, "token_auth_claims", return_value={"chatgpt_account_id": "acct"}), \
                mock.patch.object(core, "_api_retry", side_effect=fake_api), \
                mock.patch.object(core, "_api", side_effect=fake_api):
            result = core.rebind_account(
                {"email": "old@example.org", "password": "pw", "totp_secret": "JBSWY3DPEHPK3PXP",
                 "new_mailbox": row},
                events.append,
            )
        self.assertFalse(result["ok"])
        self.assertEqual(result["code"], "email_already_linked")
        self.assertEqual(begin_calls, [{"email": "one@example.org"}])
        rejected = [event for event in events if event.get("type") == "mailbox_rejected"]
        self.assertEqual(len(rejected), 1)

    def test_verify_ownership_profile_and_inbox_fallback(self):
        box = HotmailMailbox("one@example.org", "pw", "cid", "rt")
        with mock.patch.object(HotmailMailbox, "_get_json",
                               return_value={"mail": "one@example.org", "userPrincipalName": "one@example.org",
                                             "proxyAddresses": []}):
            self.assertTrue(box.verify_ownership())
        with mock.patch.object(HotmailMailbox, "_get_json",
                               return_value={"mail": "other@example.org", "proxyAddresses": []}):
            self.assertFalse(box.verify_ownership())

        def fake_json(url):
            if url.startswith("https://graph.microsoft.com/v1.0/me?"):
                raise GraphError("graph HTTP 403", code="graph_http")
            return {"id": "inbox-1"}

        with mock.patch.object(HotmailMailbox, "_get_json", side_effect=fake_json):
            self.assertTrue(box.verify_ownership())


if __name__ == "__main__":
    unittest.main()
