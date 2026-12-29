import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from engine.protocol_login import ProtocolError  # noqa: E402
from graph_mail import extract_code, parse_mail_library_text  # noqa: E402
from rebind_core import _classify_login_error, rebind_account  # noqa: E402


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


if __name__ == "__main__":
    unittest.main()
