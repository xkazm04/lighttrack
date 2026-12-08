"""Every tracked event carries a client-minted id: it is the server's idempotence key."""

import unittest

from lighttrack.client import LightTrack


class EventIdTest(unittest.TestCase):
    def test_track_sends_a_distinct_client_generated_id(self):
        lt = LightTrack(project="p")
        sent = []
        lt._emit = lambda body, path="/v1/events": sent.append(body)
        lt.track("openai", "gpt-4o", input_tokens=1)
        lt.track("openai", "gpt-4o", input_tokens=1)
        self.assertEqual(len(sent), 2)
        for b in sent:
            self.assertRegex(b["id"], r"^[0-9a-f]{32}$")
        self.assertNotEqual(sent[0]["id"], sent[1]["id"])


if __name__ == "__main__":
    unittest.main()
