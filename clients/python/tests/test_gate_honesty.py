"""Admission must say what it did not check, and a refusal or a failed refresh must leave a trace."""

import unittest

from lighttrack import AdmissionCache, BudgetExceeded, LightTrack, parse_limit_view, use_case, wrap


def client(**kw):
    kw.setdefault("quiet", False)
    return LightTrack(enabled=True, async_=False, journal=False, project="p", **kw)


class FakeOpenAI:
    """Just enough of the openai client for the wrapper to patch; records what the provider saw."""

    def __init__(self):
        self.seen = []
        outer = self

        class Completions:
            def create(self, **kw):
                outer.seen.append(kw)
                return {"model": "gpt-4o", "usage": {"prompt_tokens": 1, "completion_tokens": 1}}

        class Chat:
            completions = Completions()

        self.chat = Chat()


class Verdict(unittest.TestCase):
    def test_unobserved_admits_but_is_not_checked(self):
        v = AdmissionCache().admit(now_ms=1000)
        self.assertTrue(v.ok)
        self.assertFalse(v.checked)

    def test_observed_and_clean_is_checked(self):
        cache = AdmissionCache()
        cache.observe(parse_limit_view(200, {}, {"usage_ratio": 0.2}), now_ms=0)
        v = cache.admit(now_ms=1000)
        self.assertTrue(v.ok)
        self.assertTrue(v.checked)

    def test_stale_admits_but_is_not_checked(self):
        cache = AdmissionCache(ttl_ms=1000)
        cache.observe(parse_limit_view(200, {}, {"usage_ratio": 0.2}), now_ms=0)
        v = cache.admit(now_ms=5000)
        self.assertTrue(v.ok)
        self.assertTrue(v.stale)
        self.assertFalse(v.checked)


class Diagnostics(unittest.TestCase):
    def test_a_failed_limits_refresh_is_reported(self):
        lt = client()

        def boom(*a, **k):
            raise OSError("no route")

        lt._request = boom  # type: ignore[assignment]
        lt.refresh_limits()
        self.assertEqual(lt.diag.emitted, 1)

    def test_an_unrecorded_block_is_reported(self):
        lt = client(enforce="block")
        lt.limits.observe(parse_limit_view(200, {}, {"usage_ratio": 1.0}))
        with self.assertRaises(BudgetExceeded):
            lt.gate("summarize")
        self.assertEqual(lt.diag.emitted, 1)

    def test_a_recorded_block_needs_no_extra_warning(self):
        lt = client(enforce="block", record_blocked=True)
        lt._emit = lambda body, path="/v1/events": None  # type: ignore[assignment]
        lt.limits.observe(parse_limit_view(200, {}, {"usage_ratio": 1.0}))
        with self.assertRaises(BudgetExceeded):
            lt.gate("summarize")
        self.assertEqual(lt.diag.emitted, 0)


class ShedDraw(unittest.TestCase):
    def test_the_draw_uses_the_recorded_events_id(self):
        lt = client(enforce="block")
        lt.limits.observe(parse_limit_view(200, {}, {"usage_ratio": 0.1}))
        drawn, sent = [], []
        real = lt.limits.admit
        lt.limits.admit = lambda name=None, event_id=None, now_ms=None: (
            drawn.append(event_id), real(name=name, event_id=event_id, now_ms=now_ms))[1]
        lt._emit = lambda body, path="/v1/events": sent.append(body)  # type: ignore[assignment]
        fake = FakeOpenAI()
        wrap(fake, lt)
        fake.chat.completions.create(model="gpt-4o")
        self.assertEqual(len(drawn), 1)
        self.assertEqual(sent[0]["id"], drawn[0])

    def test_a_blocked_event_keeps_the_drawn_id(self):
        lt = client(enforce="block", record_blocked=True)
        lt.limits.observe(parse_limit_view(200, {}, {"usage_ratio": 1.0}))
        drawn, sent = [], []
        real = lt.limits.admit
        lt.limits.admit = lambda name=None, event_id=None, now_ms=None: (
            drawn.append(event_id), real(name=name, event_id=event_id, now_ms=now_ms))[1]
        lt._emit = lambda body, path="/v1/events": sent.append(body)  # type: ignore[assignment]
        with self.assertRaises(BudgetExceeded):
            lt.gate("x")
        self.assertEqual(sent[0]["id"], drawn[0])


class UseCaseName(unittest.TestCase):
    def setUp(self):
        self.lt = client()
        self.sent = []
        self.lt._emit = lambda body, path="/v1/events": self.sent.append(body)  # type: ignore[assignment]
        self.fake = FakeOpenAI()

    def test_wrap_level_name_reaches_the_event(self):
        wrap(self.fake, self.lt, name="summarize")
        self.fake.chat.completions.create(model="gpt-4o")
        self.assertEqual(self.sent[0]["name"], "summarize")

    def test_per_call_and_ambient_override_in_order(self):
        wrap(self.fake, self.lt, name="base")
        with use_case("ambient"):
            self.fake.chat.completions.create(model="gpt-4o")
            self.fake.chat.completions.create(model="gpt-4o", lt_name="percall")
        self.assertEqual([e["name"] for e in self.sent], ["ambient", "percall"])

    def test_lt_name_never_reaches_the_provider(self):
        wrap(self.fake, self.lt)
        self.fake.chat.completions.create(model="gpt-4o", lt_name="x")
        self.assertNotIn("lt_name", self.fake.seen[0])

    def test_name_scopes_the_gate(self):
        lt = client(enforce="block")
        lt.limits.observe(parse_limit_view(
            200, {}, {"usage_ratio": 1.0, "scope": {"name": "summarize"}}))
        lt._emit = lambda body, path="/v1/events": None  # type: ignore[assignment]
        fake = FakeOpenAI()
        wrap(fake, lt, name="summarize")
        with self.assertRaises(BudgetExceeded):
            fake.chat.completions.create(model="gpt-4o")


if __name__ == "__main__":
    unittest.main()
