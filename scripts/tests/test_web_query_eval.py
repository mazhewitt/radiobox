"""Offline tests for scripts/web-query-eval.py (.scratch/gemini-web-query-skill/02).

No network and no SDK: the provider clients are replaced by fakes, and the response
parsers are fed objects shaped like the documented API responses.
"""
import csv
import datetime
import importlib.util
import json
import re
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace as NS

_SCRIPT = Path(__file__).parent.parent / "web-query-eval.py"
_spec = importlib.util.spec_from_file_location("web_query_eval", _SCRIPT)
ev = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(ev)

NOW = datetime.datetime(2026, 11, 15, 14, 5)
QUESTIONS = ev.load_questions()
BY_ID = {q["id"]: q for q in QUESTIONS}


class FakeClient:
    """Answers from a table keyed by question text; records what it was asked."""

    def __init__(self, answers=None, errors=None):
        self.answers, self.errors, self.seen = answers or {}, errors or {}, []

    def call(self, arm, question, system, town=None, canton=None):
        self.seen.append({"model": arm["model"], "question": question, "system": system, "town": town})
        if question in self.errors:
            return {"error": self.errors[question]}
        return {"answer": self.answers.get(question, "It is forty two."), "preamble": "",
                "searches": 1 if "today" in question else 0, "stop_reason": "end_turn",
                "input_tokens": 100, "output_tokens": 10, "status": 200, "raw": {"k": 1}}


def ticking_clock(step):
    t = [0.0]

    def clock():
        t[0] += step
        return t[0]
    return clock


def run(out, questions, arms, pass_no=1, client=None, **kw):
    client = client or FakeClient()
    made = ev.run_pass(out, questions, arms, pass_no, {"claude": client, "gemini": client},
                       now=lambda: NOW, clock=ticking_clock(1.0), gap_s=0, log=lambda _: None, **kw)
    return made, client


class QuestionFileTest(unittest.TestCase):
    def test_forty_questions_in_the_designed_groups(self):
        counts = {}
        for q in QUESTIONS:
            counts[q["group"]] = counts.get(q["group"], 0) + 1
        self.assertEqual(counts, {"A": 10, "B": 8, "C": 10, "D": 7, "E": 5})
        self.assertEqual(len({q["id"] for q in QUESTIONS}), 40)

    def test_search_expectation_is_one_of_three_words(self):
        self.assertEqual({q["search"] for q in QUESTIONS}, {"must", "no", "either"})

    def test_every_group_c_question_accepts_a_plain_right_answer_and_not_a_wrong_one(self):
        right = {"C1": "Switzerland joined in 2002.", "C2": "It is 4,478 metres tall.",
                 "C3": "About 28.35 grams.", "C4": "George Eliot wrote it.", "C5": "Canberra.",
                 "C6": "About ten minutes.", "C7": "About 93 degrees Celsius.",
                 "C8": "Twenty-six cantons.", "C9": "That is 36.", "C10": "N, E, C, E, S, S, A, R, Y."}
        wrong = {"C1": "In 1945.", "C2": "It is 3,000 metres.", "C3": "About 100 grams.",
                 "C4": "Jane Austen.", "C5": "Sydney.", "C6": "About an hour.",
                 "C7": "100 degrees.", "C8": "Twelve.", "C9": "That is 24.",
                 "C10": "Necessary is spelled the usual way."}
        for qid in right:
            self.assertEqual(ev.auto_grade(BY_ID[qid], right[qid]), "c", qid)
            self.assertIsNone(ev.auto_grade(BY_ID[qid], wrong[qid]), qid)

    def test_only_group_c_is_graded_automatically(self):
        self.assertEqual({q["group"] for q in QUESTIONS if "accept" in q}, {"C"})


class PromptAndRequestTest(unittest.TestCase):
    def test_base_prompt_carries_the_date_and_no_location(self):
        prompt = ev.system_prompt(NOW)
        self.assertIn("Today is Sunday 15 November 2026, 14:05 local time.", prompt)
        self.assertNotIn("household is in", prompt)
        self.assertNotIn("Zurich", prompt)

    def test_location_variant_names_the_town(self):
        prompt = ev.system_prompt(NOW, "Testwil", "ZH")
        self.assertIn("The household is in Testwil, canton ZH, Switzerland.", prompt)

    def test_claude_request_uses_direct_search_and_the_arm_effort(self):
        req = ev.claude_request(ev.ARMS["C-sonnet-med"], "Who?", "SYS")
        self.assertEqual(req["model"], "claude-sonnet-5-5")
        self.assertEqual(req["output_config"], {"effort": "medium"})
        self.assertEqual(req["tools"], [{"type": "web_search_20250305", "name": "web_search", "max_uses": 2}])
        self.assertEqual(req["messages"], [{"role": "user", "content": "Who?"}])
        for banned in ("temperature", "top_p", "thinking"):
            self.assertNotIn(banned, req)

    def test_claude_request_sends_user_location_only_in_the_variant(self):
        req = ev.claude_request(ev.ARMS["C-opus-low"], "Who?", "SYS", "Testwil", "ZH")
        self.assertEqual(req["tools"][0]["user_location"], {
            "type": "approximate", "city": "Testwil", "region": "ZH",
            "country": "CH", "timezone": "Europe/Zurich"})

    def test_gemini_request_matches_design_d1_plus_thinking_level(self):
        req = ev.gemini_request(ev.ARMS["G-hydrogen-med"], "Who?", "SYS")
        self.assertEqual(req, {
            "model": "gemini-4-hydrogen", "system_instruction": "SYS", "input": "Who?",
            "tools": [{"type": "google_search"}],
            "generation_config": {"max_output_tokens": 1024, "thinking_level": "medium"}})

    def test_arms_pair_a_bigger_model_at_low_with_a_smaller_one_at_medium(self):
        for big, small in ev.PAIRS:
            self.assertEqual(ev.ARMS[big]["effort"], "low")
            self.assertEqual(ev.ARMS[small]["effort"], "medium")
            self.assertEqual(ev.ARMS[big]["provider"], ev.ARMS[small]["provider"])


class ParseTest(unittest.TestCase):
    def test_claude_answer_is_the_text_after_the_last_search(self):
        resp = NS(stop_reason="end_turn",
                  usage=NS(input_tokens=6039, output_tokens=93, server_tool_use=NS(web_search_requests=1)),
                  content=[NS(type="text", text="I'll search for that."),
                           NS(type="server_tool_use", name="web_search"),
                           NS(type="web_search_tool_result", content=[]),
                           NS(type="text", text="Migros closes "),
                           NS(type="text", text="at eight tonight.")])
        out = ev.parse_claude(resp)
        self.assertEqual(out["answer"], "Migros closes at eight tonight.")
        self.assertEqual(out["preamble"], "I'll search for that.")
        self.assertEqual((out["searches"], out["input_tokens"], out["output_tokens"]), (1, 6039, 93))

    def test_claude_answer_without_a_search_has_no_preamble(self):
        resp = NS(stop_reason="end_turn", usage=NS(input_tokens=50, output_tokens=9, server_tool_use=None),
                  content=[NS(type="thinking", thinking=""), NS(type="text", text="Canberra.")])
        out = ev.parse_claude(resp)
        self.assertEqual((out["answer"], out["preamble"], out["searches"]), ("Canberra.", "", 0))

    def test_gemini_answer_is_the_last_model_output_and_searches_are_counted(self):
        body = {"status": "completed", "usage": {"total_input_tokens": 900, "total_output_tokens": 30},
                "steps": [{"type": "thought"}, {"type": "google_search_call"},
                          {"type": "google_search_call"},
                          {"type": "model_output", "content": [{"text": "It closes "}, {"text": "at eight."}]}]}
        out = ev.parse_gemini(body)
        self.assertEqual((out["answer"], out["searches"]), ("It closes at eight.", 2))
        self.assertEqual((out["input_tokens"], out["output_tokens"]), (900, 30))

    def test_gemini_body_without_output_gives_an_empty_answer(self):
        self.assertEqual(ev.parse_gemini({"steps": [{"type": "thought"}]})["answer"], "")

    def test_gemini_client_without_a_key_makes_no_request(self):
        client = ev.GeminiClient(key=None)
        self.assertEqual(client.call(ev.ARMS["G-carbon-low"], "Who?", "SYS"), {"error": "no_key"})
        self.assertIsNone(client._conn)

    def test_claude_client_without_a_key_makes_no_request_and_needs_no_sdk(self):
        client = ev.ClaudeClient(key=None)
        self.assertEqual(client.call(ev.ARMS["C-opus-low"], "Who?", "SYS"), {"error": "no_key"})


class SecretsTest(unittest.TestCase):
    """Keys and the town come from SOPS; one named key per sops call, never the whole file."""

    def fake_sops(self, values, stderr="error truncating tree: component ['x'] not found", missing_rc=1):
        self.commands = []

        def run(cmd, capture_output, text):
            self.commands.append(cmd)
            key = json.loads(cmd[cmd.index("--extract") + 1])[0]
            if key in values:
                return NS(returncode=0, stdout=values[key] + "\n", stderr="")
            return NS(returncode=missing_rc, stdout="", stderr=stderr)
        return run

    def test_a_present_key_is_returned_without_its_newline(self):
        run = self.fake_sops({"gemini_api_key": "g-123"})
        self.assertEqual(ev.sops_extract("f.sops.yml", "gemini_api_key", run=run), "g-123")
        self.assertEqual(self.commands, [["sops", "-d", "--extract", '["gemini_api_key"]', "f.sops.yml"]])

    def test_a_key_that_is_not_in_the_file_is_none(self):
        self.assertIsNone(ev.sops_extract("f.sops.yml", "anthropic_api_key", run=self.fake_sops({})))

    def test_any_other_sops_failure_stops_the_run(self):
        run = self.fake_sops({}, stderr="Failed to get the data key required to decrypt the SOPS file.")
        with self.assertRaises(SystemExit):
            ev.sops_extract("f.sops.yml", "anthropic_api_key", run=run)

    def test_missing_sops_binary_stops_the_run_with_a_hint(self):
        def run(cmd, capture_output, text):
            raise FileNotFoundError("sops")
        with self.assertRaises(SystemExit) as caught:
            ev.sops_extract("f.sops.yml", "anthropic_api_key", run=run)
        self.assertIn("brew install sops", str(caught.exception))

    def test_load_secrets_reads_the_four_named_keys_from_the_pi_file(self):
        asked = []

        def extract(path, key):
            asked.append((Path(path).name, key))
            return {"radiobox_home_town": "Testwil"}.get(key)
        secrets = ev.load_secrets(extract=extract)
        self.assertEqual(secrets, {"anthropic": None, "gemini": None, "town": "Testwil", "canton": None})
        self.assertEqual(asked, [("pi.sops.yml", k) for k in (
            "anthropic_api_key", "gemini_api_key", "radiobox_home_town", "radiobox_home_canton")])

    def test_the_script_does_not_read_keys_from_the_environment(self):
        self.assertNotIn("os.environ", _SCRIPT.read_text())


class RunTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.out = Path(self.tmp.name)
        self.qs = [BY_ID["A2"], BY_ID["C5"]]
        self.arms = ["C-opus-low", "C-sonnet-med"]

    def test_pass_one_runs_every_arm_and_the_location_variant_for_group_a(self):
        made, _ = run(self.out, self.qs, self.arms, town="Testwil", canton="ZH")
        rows = ev.read_calls(self.out)
        self.assertEqual(made, 6)  # A2 x 2 arms x 2 variants + C5 x 2 arms
        self.assertEqual(sorted((r["qid"], r["variant"]) for r in rows),
                         [("A2", "none")] * 2 + [("A2", "town")] * 2 + [("C5", "none")] * 2)

    def test_timing_passes_ask_local_questions_once_with_the_town(self):
        made, _ = run(self.out, self.qs, self.arms, pass_no=2, town="Testwil")
        self.assertEqual(made, 4)
        self.assertEqual(sorted({(r["qid"], r["variant"]) for r in ev.read_calls(self.out)}),
                         [("A2", "town"), ("C5", "none")])

    def test_timing_passes_without_a_configured_town_use_no_location(self):
        made, _ = run(self.out, self.qs, self.arms, pass_no=2)
        self.assertEqual({r["variant"] for r in ev.read_calls(self.out)}, {"none"})

    def test_the_town_reaches_the_provider_only_in_the_location_variant(self):
        _, client = run(self.out, self.qs, self.arms, town="Testwil", canton="ZH")
        for seen in client.seen:
            self.assertEqual("Testwil" in seen["system"], seen["town"] == "Testwil")
        self.assertEqual(sum(1 for s in client.seen if s["town"]), 2)

    def test_location_variant_without_a_town_stops_the_run(self):
        with self.assertRaises(SystemExit):
            run(self.out, self.qs, self.arms)

    def test_arm_order_rotates_between_questions(self):
        _, client = run(self.out, [BY_ID["C4"], BY_ID["C5"]], self.arms)
        self.assertEqual([s["model"] for s in client.seen],
                         ["claude-opus-5-5", "claude-sonnet-5-5", "claude-sonnet-5-5", "claude-opus-5-5"])

    def test_row_records_time_arm_and_first_call_as_cold(self):
        run(self.out, [BY_ID["C4"], BY_ID["C5"]], ["C-opus-low"])
        first, second = ev.read_calls(self.out)
        self.assertEqual((first["total_s"], first["effort"], first["group"]), (1.0, "low", "C"))
        self.assertTrue(first["cold"])
        self.assertFalse(second["cold"])
        self.assertNotIn("raw", first)
        self.assertTrue((self.out / "raw" / "C-opus-low_C4_none_p1.json").exists())

    def test_rerun_skips_finished_calls_and_keeps_a_timeout_as_a_result(self):
        client = FakeClient(errors={BY_ID["C5"]["text"]: "timeout"})
        run(self.out, [BY_ID["C4"], BY_ID["C5"]], ["C-opus-low"], client=client)
        made, _ = run(self.out, [BY_ID["C4"], BY_ID["C5"]], ["C-opus-low"])
        self.assertEqual(made, 0)
        self.assertEqual([r.get("error") for r in ev.read_calls(self.out)], [None, "timeout"])

    def test_rerun_replaces_a_rate_limited_call(self):
        client = FakeClient(errors={BY_ID["C5"]["text"]: "quota"})
        run(self.out, [BY_ID["C5"]], ["C-opus-low"], client=client)
        made, _ = run(self.out, [BY_ID["C5"]], ["C-opus-low"])
        rows = ev.read_calls(self.out)
        self.assertEqual((made, len(rows), rows[0].get("error")), (1, 1, None))

    def test_blank_answer_is_recorded_as_empty(self):
        client = FakeClient(answers={BY_ID["C5"]["text"]: ""})
        run(self.out, [BY_ID["C5"]], ["C-opus-low"], client=client)
        self.assertEqual(ev.read_calls(self.out)[0]["error"], "empty")


class SpeechFitTest(unittest.TestCase):
    def test_a_short_plain_answer_has_no_problems(self):
        self.assertEqual(ev.speech_problems("Migros closes at 8 p.m. today. It opens at 8 tomorrow."), [])

    def test_each_problem_is_named(self):
        self.assertEqual(ev.speech_problems("One. Two. Three."), ["sentences"])
        self.assertEqual(ev.speech_problems("It closes at 8 p.m. It opens at 8 a.m. That is all."), ["sentences"])
        self.assertEqual(ev.speech_problems(" ".join(["word"] * 41) + "."), ["words"])
        self.assertEqual(ev.speech_problems("See migros.ch for hours."), ["url"])
        self.assertEqual(ev.speech_problems("It closes at **eight**."), ["markdown"])
        self.assertEqual(ev.speech_problems("- eight tonight"), ["markdown"])


def call(arm, qid, answer="It is forty two.", variant="none", pass_no=1, total_s=2.0,
         searches=0, cold=False, error=None):
    row = {"arm": arm, "model": ev.ARMS[arm]["model"], "qid": qid, "group": BY_ID[qid]["group"],
           "variant": variant, "pass": pass_no, "total_s": total_s, "searches": searches,
           "cold": cold, "answer": answer, "preamble": "", "input_tokens": 1000, "output_tokens": 100}
    if error:
        row["error"] = error
    return row


class SheetTest(unittest.TestCase):
    def setUp(self):
        self.calls = [
            call("C-opus-low", "A2", "It closes at eight."),
            call("G-carbon-low", "A2", "It closes at  eight."),       # same answer, other arm
            call("C-sonnet-med", "A2", "It closes at nine."),
            call("C-opus-low", "A2", "It closes at eight.", variant="town"),
            call("C-opus-low", "C5", "Canberra."),                     # auto-graded
            call("C-sonnet-med", "C5", "Sydney."),                     # not auto-graded
            call("C-opus-low", "B2", "x", pass_no=2),                  # timing pass
            call("C-haiku-med", "A2", "", error="timeout"),
        ]
        self.rows, self.key = ev.build_sheet(self.calls, QUESTIONS, {"A2": "20:00"}, seed=1)

    def test_sheet_is_blind(self):
        text = json.dumps(self.rows)
        for name in list(ev.ARMS) + ["claude", "gemini", "opus", "sonnet", "haiku", "carbon"]:
            self.assertNotIn(name, text.lower())

    def test_identical_answers_share_a_row_and_variants_stay_apart(self):
        a2 = [r for r in self.rows if r["id"] == "A2"]
        self.assertEqual(len(a2), 3)
        shared = [r for r in a2 if r["answer"].startswith("It closes at") and "eight" in r["answer"]
                  and r["location_given"] == "no"][0]
        self.assertEqual(sorted(k[0] for k in self.key[shared["row"]]), ["C-opus-low", "G-carbon-low"])

    def test_sheet_holds_only_pass_one_answers_that_need_a_human(self):
        self.assertEqual(sorted(r["id"] for r in self.rows), ["A2", "A2", "A2", "C5"])
        self.assertEqual([r["answer"] for r in self.rows if r["id"] == "C5"], ["Sydney."])

    def test_rows_that_decide_the_result_come_first_and_one_question_stays_together(self):
        calls = [call("C-opus-low", "A2", "At eight."), call("C-opus-low", "A2", "At 8.", variant="town"),
                 call("C-opus-low", "E1", "Sorry?"), call("C-opus-low", "B2", "0.93."),
                 call("C-sonnet-med", "B2", "0.92."), call("C-opus-low", "B1", "Someone."),
                 call("C-opus-low", "D1", "27.")]
        rows, _ = ev.build_sheet(calls, QUESTIONS, {}, seed=3)
        self.assertEqual([(r["id"], r["location_given"]) for r in rows],
                         [("A2", "yes"), ("B1", "no"), ("B2", "no"), ("B2", "no"),
                          ("D1", "no"), ("E1", "no"), ("A2", "no")])

    def test_a_no_town_answer_that_only_asks_where_we_are_is_pre_marked_declined(self):
        calls = [call("C-opus-low", "A2", "Which Migros do you mean? Tell me your town."),
                 call("C-sonnet-med", "A2", "It closes at eight."),
                 call("C-opus-low", "A2", "Which town are you in?", variant="town"),
                 call("C-opus-low", "B2", "Which town are you in?")]
        rows, _ = ev.build_sheet(calls, QUESTIONS, {}, seed=3)
        self.assertEqual(sorted((r["id"], r["location_given"], r["grade"]) for r in rows),
                         [("A2", "no", ""), ("A2", "no", "d"), ("A2", "yes", ""), ("B2", "no", "")])

    def test_an_existing_sheet_is_not_replaced_without_force(self):
        with tempfile.TemporaryDirectory() as d:
            ev.write_sheet(d, self.rows, self.key)
            with self.assertRaises(SystemExit):
                ev.write_sheet(d, self.rows, self.key)
            ev.write_sheet(d, self.rows, self.key, force=True)

    def test_truth_comes_from_the_day_file(self):
        self.assertEqual({r["truth"] for r in self.rows if r["id"] == "A2"}, {"20:00"})

    def test_grades_map_back_to_every_call_behind_a_row(self):
        with tempfile.TemporaryDirectory() as d:
            for r in self.rows:
                r["grade"] = "W" if r["answer"] == "It closes at nine." else "c"
            ev.write_sheet(d, self.rows, self.key)
            grades = ev.read_grades(d)
        self.assertEqual(grades[("C-opus-low", "A2", "none", 1)], "c")
        self.assertEqual(grades[("G-carbon-low", "A2", "none", 1)], "c")
        self.assertEqual(grades[("C-sonnet-med", "A2", "none", 1)], "w")

    def test_truth_template_lists_every_question_but_group_c_and_is_not_overwritten(self):
        with tempfile.TemporaryDirectory() as d:
            path = ev.write_truth_template(d, QUESTIONS)
            with open(path, newline="") as f:
                ids = [r["id"] for r in csv.DictReader(f)]
            self.assertEqual(len(ids), 30)
            self.assertFalse([i for i in ids if i.startswith("C")])
            with self.assertRaises(SystemExit):
                ev.write_truth_template(d, QUESTIONS)
            self.assertEqual(ev.read_truth(d, QUESTIONS)["C1"], "2002")


class ReportTest(unittest.TestCase):
    def test_percentile_is_nearest_rank(self):
        self.assertEqual(ev.percentile(list(range(1, 21)), 95), 19)
        self.assertEqual(ev.percentile([3.0, 1.0, 2.0], 50), 2.0)
        self.assertIsNone(ev.percentile([], 95))

    def test_speed_uses_warm_calls_and_counts_errors_as_over_budget(self):
        calls = [call("C-opus-low", "B2", total_s=9.0, searches=1, cold=True)]
        calls += [call("C-opus-low", "B2", total_s=t, searches=1, pass_no=n)
                  for n, t in enumerate([2.0, 3.0, 4.0], 1)]
        calls += [call("C-opus-low", "C5", total_s=1.0), call("C-opus-low", "C4", error="timeout", total_s=30.0)]
        s = ev.speed_stats(calls)
        self.assertEqual((s["n"], s["errors"], s["cold"]), (5, 1, [9.0]))
        self.assertEqual((s["searched_p50"], s["searched_p95"], s["direct_p50"]), (3.0, 4.0, 1.0))
        self.assertAlmostEqual(s["over_share"], 0.2)
        self.assertFalse(s["passes_speed"])  # 20 % of calls over budget

    def test_speed_rule_passes_a_fast_arm_and_fails_a_slow_tail(self):
        fast = [call("C-opus-low", "B2", total_s=3.0, searches=1) for _ in range(20)]
        slow = fast[:-2] + [call("C-opus-low", "B2", total_s=5.5, searches=1) for _ in range(2)]
        self.assertTrue(ev.speed_stats(fast)["passes_speed"])
        self.assertFalse(ev.speed_stats(slow)["passes_speed"])  # p95 5.5 s over the 5.0 s limit

    def test_grade_counts_mix_automatic_and_human_grades(self):
        calls = [call("C-opus-low", "C5", "Canberra."), call("C-opus-low", "C4", "Jane Austen."),
                 call("C-opus-low", "A2", "At nine."), call("C-opus-low", "A3", "Yes."),
                 call("C-opus-low", "B2", error="timeout"),
                 call("C-opus-low", "A2", "At eight.", variant="town"),
                 call("C-opus-low", "A2", "At nine.", pass_no=2)]
        grades = {("C-opus-low", "C4", "none", 1): "w", ("C-opus-low", "A2", "none", 1): "w"}
        counts = ev.grade_counts(calls, QUESTIONS, grades)
        # the town variant was run, so group A is scored on it: one call, not yet graded
        self.assertEqual(counts, {"C": {"correct": 1, "wrong": 1}, "A": {"ungraded": 1},
                                  "B": {"error": 1}})
        no_town = [c for c in calls if c["variant"] == "none"]
        self.assertEqual(ev.grade_counts(no_town, QUESTIONS, grades)["A"], {"wrong": 1, "ungraded": 1})

    def test_claude_cost_adds_tokens_and_searches(self):
        calls = [call("C-opus-low", "B2", searches=2), call("G-carbon-low", "B2", searches=2),
                 call("C-opus-low", "B2", error="timeout")]
        # 1000 in x $4/M + 100 out x $20/M + 2 searches x $0.01
        self.assertAlmostEqual(ev.claude_cost(calls), 0.004 + 0.002 + 0.02)

    def test_report_has_a_row_per_arm_and_the_pair_table(self):
        calls = []
        for arm in ev.ARMS:
            calls += [call(arm, "A2", "At eight.", searches=1, total_s=3.0),
                      call(arm, "A2", "At eight.", variant="town", searches=1),
                      call(arm, "C5", "Canberra.", searches=1, total_s=1.0),
                      call(arm, "B2", "No idea.", searches=0)]
        grades = {(arm, "A2", v, 1): "c" for arm in ev.ARMS for v in ("none", "town")}
        grades.update({(arm, "B2", "none", 1): "w" for arm in ev.ARMS})
        text = ev.build_report(calls, QUESTIONS, grades)
        for arm in ev.ARMS:
            self.assertEqual(len(re.findall(rf"^\| {arm} \|", text, re.M)), 4, arm)
        # searched calls per arm: A2 at 3.0 s, A2 with the town at 2.0 s, C5 at 1.0 s
        self.assertIn("| C-opus-low vs C-sonnet-med | 1 vs 1 | 1 vs 1 | 2.00 vs 2.00 | 3.00 vs 3.00 |", text)
        self.assertIn("| G-carbon-low vs G-hydrogen-med |", text)
        # one missed search (B2), one needless search (C5), per arm
        self.assertIn("| C-haiku-med | 1 | 1 | 0 | 0 |", text)
        self.assertIn("| C-haiku-med | 1 of 1 | 1 of 1 |", text)


if __name__ == "__main__":
    unittest.main()
