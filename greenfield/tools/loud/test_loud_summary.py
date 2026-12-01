#!/usr/bin/env python3
"""Unit tests of loud-summary.py's parser and owner matcher on small hand-written snippets.

    python3 -I greenfield/tools/loud/test_loud_summary.py"""

import contextlib
import importlib.util
import io
import os
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True  # no __pycache__ next to the script
HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("loud_summary", os.path.join(HERE, "loud-summary.py"))
ls = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ls)

SHORT = "buffer view not on 4 bytes"
NULL = "buffer view not on 4 bytes over no title memory (null)"
TAIL = "buffer view not on 4 bytes past its title memory (tail reads 0)"
LANES = "pipeline with a program whose lane branches stayed per lane (lanes that skip them read old scalars, lane writes lost)"
COLON = "address 0 handed to the GPU: root view (no zero buffer)"

LOG_TXT = f"""\
\x1b[2m2026-01-02T10:00:00.000000Z\x1b[0m \x1b[32m INFO\x1b[0m loader: start
\x1b[2m2026-01-02T10:00:07.500000Z\x1b[0m \x1b[32m INFO\x1b[0m gpu: frame presented
ERROR rule32 {TAIL}: vkback: 0xd00000009 len 196599 of 2621440  (current pipeline 0x30, present 921) [at src/exact.rs:296, thread vkback-live, hit 1]
\x1b[2m2026-01-02T10:00:09.000000Z\x1b[0m \x1b[31mERROR\x1b[0m hle::loud: ERROR invariant pool count below zero: queue 3 [at src/x.rs:10, thread main, hit 1]
\x1b[2m2026-01-02T10:00:10.000000Z\x1b[0m \x1b[31mERROR\x1b[0m hle::loud: ERROR invariant pool count below zero: 64 hits so far (counted only)
ERROR rule32 {COLON}: vkback: pipeline 0x2 slot 3 (current pipeline 0x2, present 950) [at src/lib.rs:1, thread vkback-live, hit 16; later hits of this kind are counted only]
"""

VK_LOG = f"""\
vkback live: renderer up
ERROR rule32 {TAIL}: vkback: 0xd00000009 len 196599 of 2621440  (current pipeline 0x30, present 921) [at src/exact.rs:296, thread vkback-live, hit 1]
ERROR rule32 {TAIL}: vkback: 0xd00000005 len 196603 of 2621440  (current pipeline 0x0, present 1180) [at src/exact.rs:296, thread vkback-live, hit 2]
  rule-32 errors this window: {TAIL} (+2, 2 total)
ERROR rule32 {COLON}: vkback: pipeline 0x2 slot 3 (current pipeline 0x2, present 950) [at src/lib.rs:1, thread vkback-live, hit 16; later hits of this kind are counted only]
  rule-32 errors this window: {TAIL} (+1, 3 total); {COLON} (+30, 40 total)
VKB_STRICT abort: ERROR rule32 {NULL}: vkback: 0xb00000009 len 64 (current pipeline 0x0, present 1200) [at src/exact.rs:208, thread vkback-live, hit 1] (stack in log.txt)
"""


class Parse(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        d = self.dir.name
        for name, text in (("log.txt", LOG_TXT), ("vk.log", VK_LOG)):
            with open(os.path.join(d, name), "w") as f:
                f.write(text)
        self.paths = [os.path.join(d, "log.txt"), os.path.join(d, "vk.log")]
        self.kinds, self.notes = ls.parse(self.paths)

    def tearDown(self):
        self.dir.cleanup()

    def test_kinds_and_counts(self):
        k = self.kinds
        self.assertEqual(list(k), [TAIL, "pool count below zero", COLON, NULL])
        # Counts: highest of stats total, hit number, counted-only number; never added across the two files.
        self.assertEqual(k[TAIL].hits, 3)
        self.assertEqual(k[COLON].hits, 40)
        self.assertEqual(k["pool count below zero"].hits, 64)
        self.assertEqual(k["pool count below zero"].tag, "invariant")
        self.assertTrue(k[NULL].strict)
        self.assertFalse(k[TAIL].strict)

    def test_kind_with_colon(self):
        self.assertIn(COLON, self.kinds)
        self.assertNotIn("address 0 handed to the GPU", self.kinds)

    def test_first_seen(self):
        start = ls.log_start_of(self.paths[:1])
        self.assertEqual(start, "2026-01-02 10:00:00")
        self.assertEqual(ls.first_seen_text(self.kinds[TAIL], start), "10:00:07 UTC, +7 s, present 921")
        # Only in vk.log (no times there): the present number.
        self.assertEqual(ls.first_seen_text(self.kinds[NULL], start), "present 1200")

    def test_split_kind_without_stats(self):
        self.assertEqual(ls.split_kind("some kind: detail: more", set()), "some kind")
        self.assertEqual(ls.split_kind(f"{COLON}: vkback: x", set()), COLON)
        self.assertEqual(ls.split_kind(f"{COLON}: x", {COLON}), COLON)


class Match(unittest.TestCase):
    KINDS = [SHORT, NULL, TAIL, LANES]

    def owns(self, kind, text):
        return ls.owns(kind, text, self.KINDS)

    def test_quoted_full_kind(self):
        text = f'- "{TAIL}": 4 logged. An unaligned view whose tail runs past ...'
        self.assertTrue(self.owns(TAIL, text))
        self.assertFalse(self.owns(NULL, text))

    def test_quote_across_line_breaks_and_case(self):
        text = '  - "Buffer view not on 4 bytes past its title\n    memory (tail reads 0)": cause not looked at yet.'
        self.assertTrue(self.owns(TAIL, ls.sections(text, "T")[0][1]))

    def test_specific_leading_part(self):
        text = 'loud error "pipeline with a program whose lane branches stayed per lane" is counted'
        self.assertTrue(self.owns(LANES, text))

    def test_short_quote_does_not_own_longer_kind(self):
        text = f'"{SHORT}": own copy of constants'
        self.assertTrue(self.owns(SHORT, text))
        self.assertFalse(self.owns(NULL, text))
        self.assertFalse(self.owns(TAIL, text))

    def test_long_quote_does_not_own_short_kind(self):
        self.assertFalse(self.owns(SHORT, f'"{NULL}"'))
        self.assertFalse(self.owns(SHORT, f"the {NULL} case"))

    def test_leading_part_needs_word_boundary(self):
        self.assertFalse(ls.owns("pipeline with a program whose lane branches stayed per lanes gone",
                                 '"pipeline with a program whose lane branches stayed per lane"', []))

    def test_unquoted_full_kind(self):
        self.assertTrue(self.owns(TAIL, f"Errors: {TAIL}, seen twice."))
        self.assertFalse(self.owns(SHORT, f"{SHORT} (own copy, constants)"))
        self.assertFalse(self.owns(SHORT, f"x{SHORT}."))

    def test_sections_names(self):
        md = "# Tasks\n### Loud-fail counters\n- **Known:** quoted here\n### Other\ntext\n"
        names = [n for n, _ in ls.sections(md, "TASKS.md", rows=False)]
        self.assertEqual(names, ["TASKS.md: Tasks", "TASKS.md: Loud-fail counters", "TASKS.md: Other"])
        q = "# Queue\n- **row-a** (date): fix it\n| 1 | row-b | scope | state |\n|---|---|---|---|\n"
        names = [n for n, _ in ls.sections(q, "queue.md")]
        self.assertEqual(names, ["queue.md: Queue", "queue.md: row row-a (under Queue)", "queue.md: row row-b (under Queue)"])


class Issues(unittest.TestCase):
    def test_pages_skip_pulls_and_header_only(self):
        seen = []

        class Resp(io.BytesIO):
            def __init__(self, body, link):
                super().__init__(body.encode())
                self.headers = {"Link": link}

            def __enter__(self):
                return self

            def __exit__(self, *a):
                return False

        def fake(req, timeout):
            seen.append(req)
            if "page=2" in req.full_url:
                return Resp('[{"number": 7, "title": "loud", "body": "\\"%s\\" fires"}]' % TAIL, "")
            return Resp('[{"number": 5, "title": "a pull", "body": "", "pull_request": {}}]',
                        '<https://api.example/issues?page=2>; rel="next"')

        notes = []
        old, ls.urllib.request.urlopen = ls.urllib.request.urlopen, fake
        os.environ["GH_TOKEN_SAVED"] = os.environ.get("GH_TOKEN", "")
        os.environ["GH_TOKEN"] = "secret-token"
        try:
            parts = ls.issue_parts("o/r", notes.append)
        finally:
            ls.urllib.request.urlopen = old
            saved = os.environ.pop("GH_TOKEN_SAVED")
            if saved:
                os.environ["GH_TOKEN"] = saved
            else:
                del os.environ["GH_TOKEN"]
        self.assertEqual([n for n, _ in parts], ["issue #7 loud"])
        self.assertTrue(ls.owns(TAIL, parts[0][1], [TAIL]))
        self.assertEqual(len(seen), 2)
        self.assertEqual(seen[0].get_header("Authorization"), "Bearer secret-token")
        self.assertNotIn("secret-token", seen[0].full_url)
        self.assertEqual(notes, [])

    def test_no_token(self):
        notes = []
        saved = os.environ.pop("GH_TOKEN", None)
        try:
            self.assertEqual(ls.issue_parts("o/r", notes.append), [])
        finally:
            if saved is not None:
                os.environ["GH_TOKEN"] = saved
        self.assertEqual(len(notes), 1)


class Main(unittest.TestCase):
    def setUp(self):
        q = contextlib.redirect_stdout(io.StringIO())
        q.__enter__()
        self.addCleanup(q.__exit__, None, None, None)

    def test_report_and_exit_codes(self):
        with tempfile.TemporaryDirectory() as d:
            with open(os.path.join(d, "vk.log"), "w") as f:
                f.write(VK_LOG)
            tasks = os.path.join(d, "TASKS.md")
            with open(tasks, "w") as f:
                f.write(f'### Loud-fail counters\n- "{TAIL}": cause open.\n')
            env = os.environ.pop("GH_TOKEN", None)
            try:
                self.assertEqual(ls.main([d, "--tasks", tasks, "--color", "never", "--issues"]), 0)
                self.assertEqual(ls.main([d, "--tasks", tasks, "--color", "never", "--strict"]), 3)
            finally:
                if env is not None:
                    os.environ["GH_TOKEN"] = env
            with open(os.path.join(d, "loud.txt")) as f:
                out = f.read()
            self.assertIn(f"known    {TAIL}", out)
            self.assertIn(f"UNKNOWN  {NULL}", out)
            self.assertIn("<- TASKS.md: Loud-fail counters", out)
            with open(tasks, "w") as f:
                f.write(f'"{TAIL}" "{COLON}" "{NULL}"\n')
            self.assertEqual(ls.main([d, "--tasks", tasks, "--color", "never", "--strict"]), 0)

    def test_no_errors(self):
        with tempfile.TemporaryDirectory() as d:
            with open(os.path.join(d, "vk.log"), "w") as f:
                f.write("vkback live: renderer up\n")
            self.assertEqual(ls.main([d, "--tasks", os.path.join(d, "none.md"), "--strict"]), 0)
            with open(os.path.join(d, "loud.txt")) as f:
                self.assertIn("none", f.read())


if __name__ == "__main__":
    unittest.main()
