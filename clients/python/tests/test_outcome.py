"""`LightTrack.outcome()`: one POST to /v1/outcomes, never a raise, and never the app's `source`."""

import unittest
from datetime import datetime, timezone

from lighttrack.client import LightTrack


class OutcomeTest(unittest.TestCase):
    def _client(self, **kw):
        lt = LightTrack(**kw)
        sent = []
        lt._emit = lambda body, path="/v1/events": sent.append((path, body))
        return lt, sent

    def test_outcome_posts_one_fact_and_returns_its_id(self):
        lt, sent = self._client(project="p", source="checkout-service")
        when = datetime(2026, 12, 1, 10, 0, tzinfo=timezone.utc)
        oid = lt.outcome("thumb", event_id="e-1", value=0, actor="user-7", observed_at=when)
        self.assertEqual(len(sent), 1)
        path, body = sent[0]
        self.assertEqual(path, "/v1/outcomes")
        self.assertRegex(oid, r"^[0-9a-f]{32}$")
        self.assertEqual(body, {
            "id": oid, "project_id": "p", "subject": "event:e-1", "signal": "thumb",
            "value": 0, "actor": "user-7", "observed_at": "2026-12-01T10:00:00+00:00",
        })

    def test_a_naive_datetime_is_read_as_utc(self):
        lt, sent = self._client()
        lt.outcome("merged", trace_id="t-1", observed_at=datetime(2026, 12, 1, 10, 0))
        self.assertEqual(sent[0][1]["observed_at"], "2026-12-01T10:00:00+00:00")

    def test_a_malformed_call_is_reported_not_raised_and_sends_nothing(self):
        lt, sent = self._client()
        warned = []
        lt.diag.warn = lambda kind, message: warned.append((kind, message))
        self.assertIsNone(lt.outcome("merged"))
        self.assertIsNone(lt.outcome("merged", event_id="e", trace_id="t"))
        self.assertEqual(sent, [])
        self.assertEqual([k for k, _ in warned], ["outcome-invalid", "outcome-invalid"])
        self.assertIn("subject_required", warned[0][1])
        self.assertTrue(all(m.isascii() for _, m in warned))

    def test_a_disabled_client_sends_nothing(self):
        lt, sent = self._client(enabled=False)
        self.assertIsNone(lt.outcome("merged", event_id="e-1"))
        self.assertEqual(sent, [])


if __name__ == "__main__":
    unittest.main()
