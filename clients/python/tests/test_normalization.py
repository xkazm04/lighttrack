"""The event a caller's `track()` produces: measured counts only, the original provider, the error."""

import unittest

from lighttrack.client import LightTrack
from lighttrack.instrument import _record, _InFlight


def capture():
    lt = LightTrack(project="p", journal=False, async_=False)
    sent = []
    lt._emit = lambda body, path="/v1/events": sent.append(body)
    return lt, sent


class Usage(unittest.TestCase):
    def test_unmeasured_counts_are_omitted_and_marked(self):
        lt, sent = capture()
        lt.track("openai", "gpt-4o")
        ev = sent[0]
        self.assertNotIn("usage", ev)
        self.assertEqual(ev["metadata"]["lt_usage_unreported"], ["input", "output"])

    def test_measured_zero_is_sent_and_unmarked(self):
        lt, sent = capture()
        lt.track("openai", "gpt-4o", input_tokens=0, output_tokens=0)
        self.assertEqual(sent[0]["usage"], {"input": 0, "output": 0})
        self.assertNotIn("metadata", sent[0])

    def test_partial_usage_names_the_missing_field(self):
        lt, sent = capture()
        lt.track("openai", "gpt-4o", input_tokens=12)
        self.assertEqual(sent[0]["usage"], {"input": 12})
        self.assertEqual(sent[0]["metadata"]["lt_usage_unreported"], ["output"])

    def test_caller_metadata_survives_and_is_not_mutated(self):
        lt, sent = capture()
        mine = {"k": 1}
        lt.track("openai", "gpt-4o", metadata=mine)
        self.assertEqual(sent[0]["metadata"]["k"], 1)
        self.assertEqual(mine, {"k": 1})

    def test_span_without_usage_does_not_invent_zero(self):
        lt, sent = capture()
        with lt.span("openai", "gpt-4o"):
            pass
        self.assertNotIn("usage", sent[0])

    def test_provider_response_without_usage(self):
        lt, sent = capture()
        lt.track_openai({"model": "gpt-4o-mini"})
        self.assertNotIn("usage", sent[0])
        self.assertEqual(sent[0]["metadata"]["lt_usage_unreported"], ["input", "output"])


class Provider(unittest.TestCase):
    def test_collapsed_spelling_keeps_original(self):
        lt, sent = capture()
        lt.track("azure", "gpt-4o", input_tokens=1, output_tokens=1)
        self.assertEqual(sent[0]["provider"], "openai")
        self.assertEqual(sent[0]["metadata"]["lt_provider"], "azure")


class Errors(unittest.TestCase):
    def test_wrapper_records_class_and_status(self):
        lt, sent = capture()

        class RateLimitError(Exception):
            status_code = 429

        flight = _InFlight("t", "s", None, None)
        _record(lt, "openai", lambda r: (None, None, None, None), "chat", "gpt-4o", 5, None,
                RateLimitError("slow down"), flight)
        ev = sent[0]
        self.assertEqual(ev["error"], "slow down")
        self.assertEqual(ev["metadata"]["lt_error_type"], "RateLimitError")
        self.assertEqual(ev["metadata"]["lt_error_status"], 429)
        self.assertNotIn("usage", ev)


class Recovered(unittest.TestCase):
    def test_usage_unknown_marks_event(self):
        lt, sent = capture()
        lt.track("openai", "gpt-4o", usage_unknown=True)
        self.assertEqual(sent[0]["metadata"]["lt_usage_unreported"], ["input", "output"])


if __name__ == "__main__":
    unittest.main()
