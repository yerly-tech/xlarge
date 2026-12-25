#!/usr/bin/env python3
"""The tests of compare-datastores: `just test-compare-datastores`.

`Values`, `Reading` and `Takeouts` use the standard library. `Servers` starts two in-memory servers of
the version docs/upstream.toml pins (SURREAL and SURREAL_B name another build
for each), writes to them, and reads what the tool says as a person would.
"""

import importlib.machinery
import importlib.util
import json
import os
import secrets
import socket
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.request
import uuid
from base64 import b64encode
from decimal import Decimal
from pathlib import Path

HERE = Path(__file__).resolve().parent
TOOL = HERE / "compare-datastores"
sys.dont_write_bytecode = True
loader = importlib.machinery.SourceFileLoader("compare_datastores", str(TOOL))
tool = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
loader.exec_module(tool)


def found(a, b):
    return [(path, what) for path, what, _, _ in tool.differences(a, b)]


class Values(unittest.TestCase):
    def test_the_order_of_keys_does_not_count(self):
        self.assertEqual(found({"a": 1, "b": {"c": 2, "d": 3}}, {"b": {"d": 3, "c": 2}, "a": 1}), [])

    def test_a_number_is_compared_by_value(self):
        for a, b in [(1, 1.0), (1, Decimal("1")), (1, Decimal("1.00")), (-0.0, 0), (float("nan"), float("nan"))]:
            self.assertEqual(found(a, b), [], (a, b))
        self.assertEqual(found(1, 2.0), [("", "changed")])
        self.assertEqual(found(2**53 + 1, float(2**53)), [("", "changed")])
        self.assertEqual(found(1, True), [("", "int in A, bool in B")])

    def test_a_float_against_a_decimal_is_its_own_kind(self):
        self.assertEqual(found({"p": 0.1}, {"p": Decimal("0.10")}), [("p", "same number, float in A and decimal in B")])
        self.assertEqual(found({"p": Decimal("1")}, {"p": 1.0}), [("p", "same number, decimal in A and float in B")])
        self.assertEqual(found({"p": 0.1}, {"p": Decimal("0.2")}), [("p", "changed")])

    def test_a_datetime_is_an_instant(self):
        here, there = tool.instant("2026-01-01T03:00:00.5+03:00"), tool.instant("2026-01-01T00:00:00.500Z")
        self.assertEqual(here, there)
        self.assertEqual(tool.literal(here), "d'2026-01-01T00:00:00.5Z'")
        self.assertEqual(found(here, tool.instant("2026-01-01T00:00:00.500000001Z")), [("", "changed")])
        with self.assertRaises(ValueError):
            tool.instant("2026-01-01T03:00:00")

    def test_what_prints_alike_is_not_alike(self):
        self.assertEqual(found("partner", tool.Table("partner")), [("", "string in A, table in B")])
        self.assertEqual(found("partner:1", tool.Record("partner", 1)), [("", "string in A, record in B")])
        self.assertEqual(found(tool.Record("partner", 1), tool.Record("partner", "1")), [("", "changed")])

    def test_none_is_a_field_that_is_not_there_and_null_is_one_that_is(self):
        self.assertEqual(found({"a": tool.NONE}, {}), [])
        self.assertEqual(found({"a": None}, {}), [("a", "only in A")])
        self.assertEqual(found([1, tool.NONE], [1]), [("[1]", "only in A")])

    def test_a_path_names_the_place(self):
        a = {"lines": [{"price": 1}, {"price": 2}], "odd key": 1}
        b = {"lines": [{"price": 1}, {"price": 3}, {"price": 4}], "odd key": 2}
        self.assertEqual(found(a, b), [("lines[1].price", "changed"), ("lines[2]", "only in B"), ("`odd key`", "changed")])

    def test_a_set_has_no_order(self):
        self.assertEqual(found(tool.Set([2, 1]), tool.Set([1, 2])), [])
        self.assertEqual(found(tool.Set([1]), [1]), [("", "set in A, array in B")])

    def test_when_a_record_was_made(self):
        moment = tool.instant("2026-01-01T00:00:00Z")

        def born(key, **fields):
            return tool.born({"id": tool.Record("t", key), **fields})

        self.assertEqual(born("x", created_at=moment), moment)
        self.assertEqual(born("01ARZ3NDEKTSV4RRFFQ69G5FAV"), tool.instant("2016-07-30T23:54:10.259Z"))
        self.assertEqual(born(uuid.UUID(int=(moment.seconds * 1000 << 80) + (7 << 76) + (2 << 62))), moment)
        self.assertIsNone(born("x", at=moment))

    def test_no_control_character_reaches_the_terminal(self):
        self.assertEqual(tool.shown("a\x1b[2Jb\n"), r"a\x1b[2Jb\n")


class Reading(unittest.TestCase):
    def test_an_answer_of_3_3_5(self):
        # SELECT * FROM t:['a', 2, { z: 1 }], as the server sent it: an array, a
        # float, a decimal, bytes, a datetime, a duration, a record, a table, NULL.
        sent = (b"\xaaaa\x82\x01!abBabad\xcac1.5bdt\xcc\x82\x1aiU\xb9\x00\x1a\x1d\xcde\x00bdu\xce\x81\x19\x0e\x10"
                b"af\xf9>\x00bid\xc8\x82at\x83aa\x02\xa1az\x01an\xf6ar\xc8\x82at\x02btb\xc7at")
        record = tool.decode(sent)
        self.assertEqual(record, {
            "a": [1, -2], "b": b"ab", "d": Decimal("1.5"), "dt": tool.instant("2026-01-01T00:00:00.5Z"),
            "du": tool.Duration(3600, 0), "f": 1.5, "id": tool.Record("t", ["a", 2, {"z": 1}]), "n": None,
            "r": tool.Record("t", 2), "tb": tool.Table("t")})
        self.assertEqual(tool.literal(record["id"]), "`t`:['a', 2, { \"z\": 1 }]")

    def test_half_an_answer_is_refused(self):
        for sent in (b"\x82\x01", b"\x63ab", b"\x19\x01", b"\x01\x01"):
            with self.assertRaises((ValueError, IndexError)):
                tool.decode(sent)

    def test_only_a_read_is_sent(self):
        server = tool.Server("A", "http://127.0.0.1:1", ("root", "x"), 1)
        for statement in ("USE NS a;", "DELETE t;", "CREATE t;"):
            with self.assertRaises(ValueError):
                server.ask(statement)

    def test_a_name_no_header_carries_is_said_to_be_that(self):
        server = tool.Server("A", "http://127.0.0.1:1", ("root", "x"), 1)
        with self.assertRaisesRegex(tool.Fatal, "ASCII only"):
            server.ask("INFO FOR NS;", "na☃ve")

    def test_a_login_in_the_address_is_refused(self):
        with self.assertRaises(tool.Fatal):
            tool.Server("A", "http://root:x@127.0.0.1:1", ("root", "x"), 1)


class Takeouts(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.a, self.b = [Path(folder.name) / name for name in ("before.xlarge", "after.xlarge")]

    def write(self, path, rows):
        path.write_text(json.dumps(dict(format="xlarge-takeout/2", tenant="acme", rows=rows, files=0)) + "\n")

    def compare(self, code, *options):
        result = subprocess.run([sys.executable, TOOL, self.a, self.b, *options],
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        self.assertEqual(result.returncode, code, result.stdout[:500])
        self.assertNotIn("PRIVATE", result.stdout)
        return result.stdout

    def test_50000_in_one_insert(self):
        # Produce one large JSON line without allocating it in the test either.
        for path, ids in ((self.a, range(50000)), (self.b, reversed(range(50000)))):
            with path.open("w") as out:
                out.write('{"format":"xlarge-takeout/2","tenant":"acme","rows":"INSERT [')
                for i, key in enumerate(ids):
                    if i:
                        out.write(",")
                    out.write("{id:t:%d, data:'%s'}" % (key, "x" * 1024))
                out.write('];","files":0}\n')
        # Measure only the comparator process, in KiB on Linux and bytes on macOS.
        probe = """import resource, subprocess, sys
result = subprocess.run(sys.argv[1:])
print(resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss)
sys.exit(result.returncode)
"""
        result = subprocess.run([sys.executable, "-c", probe, sys.executable, TOOL, self.a, self.b],
                                text=True, stdout=subprocess.PIPE, check=True)
        self.assertIn("t: A 50000, B 50000", result.stdout)
        kib = int(result.stdout.splitlines()[-1]) // (1024 if sys.platform == "darwin" else 1)
        print(f"50,000 records per side: peak RSS {kib} KiB")
        self.assertLess(kib, 64 * 1024)

    def test_one_missing_record(self):
        self.write(self.a, "INSERT [{id:t:a}, {id:t:b}];")
        self.write(self.b, "INSERT [{id:t:a}];")
        out = self.compare(1)
        self.assertIn("missing   t:b", out)
        self.assertIn("differences: 1", out)

    def test_only_a_sealed_field_changes(self):
        self.write(self.a, "INSERT [{id:t:a, sealed:'PRIVATE-before'}];")
        self.write(self.b, "INSERT [{id:t:a, sealed:'PRIVATE-after'}];")
        out = self.compare(1)
        self.assertIn("different t:a", out)
        self.assertIn("sealed: changed", out)
        self.assertIn("differences: 1", out)

    def test_upgrade_help(self):
        for lang in ("en", "tr", "de"):
            text = subprocess.check_output([sys.executable, TOOL, "--lang", lang, "--help"], text=True)
            for phrase in ("3.3.5", "4.1.5", "admin tenant export", "before.xlarge after.xlarge"):
                self.assertIn(phrase, text)
            self.assertNotIn("--values", text)

    def test_equal_real_335_export(self):
        self.a = self.b = HERE.parents[1] / "src/apps/server/tests/fixtures/surrealdb-3.3.5/workspace.json"
        out = self.compare(0)
        self.assertIn("784 tables, 3191 records in A, 3191 in B", out)
        self.assertIn("no difference", out)

    def test_missing_extra_and_changed_are_stable_and_private(self):
        self.write(self.a, "INSERT [{id:t:2, personal:'PRIVATE'}, {id:t:1, seal:'PRIVATE'}];")
        self.write(self.b, "INSERT [{id:t:3}, {id:t:2, personal:'other'}];")
        before = [path.read_bytes() for path in (self.a, self.b)]
        out = self.compare(1)
        self.assertEqual(out, self.compare(1))
        for phrase in ("t: A 2, B 2", "missing   t:1", "extra     t:3", "different t:2",
                       "personal: changed", "missing 1, extra 1, changed 1", "differences: 3"):
            self.assertIn(phrase, out)
        self.assertEqual(before, [path.read_bytes() for path in (self.a, self.b)])
        self.compare(2, "--values")

    def test_spelling_and_real_change_in_one_record(self):
        self.write(self.a, "INSERT [{id:t:a, n:1.00dec, d:1m, absent:NONE, lines:[{x:1}]}];")
        self.write(self.b, "INSERT [{n:1.0dec, id:t:a, d:60s, lines:[{x:2}]}];")
        out = self.compare(1)
        for phrase in ("decimal spelling", "duration spelling", "NONE vs missing", "field order",
                       "representations 4", "lines[0].x: changed", "differences: 1"):
            self.assertIn(phrase, out)
        self.write(self.b, json.loads(self.b.read_text())["rows"].replace("x:2", "x:1"))
        self.assertIn("representations 4", self.compare(0))

    def test_typed_exports(self):
        before = """INSERT [{id:t:[1,'a'], items:{1, 2}, kind:t, note:'1.50dec'}];"""
        self.write(self.a, before)
        self.write(self.b, before.replace("kind:t", "kind:type::table('t')").replace("1.50", "1.5"))
        out = self.compare(1)
        self.assertIn("kind: table spelling", out)
        self.assertIn("note: changed", out)

    def test_escaped_chunks_and_attachments(self):
        data = "x" * 65530 + "'; INSERT [{id:t:2}];" + chr(0x2603)
        for path in (self.a, self.b):
            self.write(path, "INSERT [{id:t:1, note:" + json.dumps(data) + "}];")
            path.write_text(path.read_text().replace('"files": 0', '"files": 1') + '{"key":"x","bytes":""}\n')
        self.assertIn("t: A 1, B 1", self.compare(0))
        self.b.write_text(self.b.read_text().splitlines()[0] + "\n")
        self.compare(2)

    def test_definitions_including_events(self):
        rows = """DEFINE TABLE t; DEFINE FIELD OVERWRITE f ON t TYPE string;
                  DEFINE INDEX i ON t FIELDS f; DEFINE EVENT e ON t WHEN true THEN { THROW 'PRIVATE;'; };
                  DEFINE FUNCTION fn::check() { RETURN 'PRIVATE'; };"""
        self.write(self.a, rows)
        self.write(self.b, rows.replace("TABLE t;", "TABLE t SCHEMAFULL;").replace("string", "bool")
                   .replace("FIELDS f", "FIELDS g").replace("PRIVATE", "changed"))
        out = self.compare(1)
        for kind in ("table", "field", "index", "event", "function"):
            self.assertIn(kind, out)
        self.assertIn("differences: 5", out)

    def test_unreadable_truncated_or_duplicate_is_not_equal(self):
        self.compare(2)
        for invalid in ("INSERT [{id:t:a other:'PRIVATE'}];", "INSERT [{id:t:a}", "INSERT [{id:t:a},{id:t:a}];", "DELETE t;"):
            for path in (self.a, self.b):
                self.write(path, invalid)
            self.compare(2)


class Running:
    """One in-memory server, its password drawn for this run."""

    def __init__(self, program, folder, name):
        with socket.socket() as free:
            free.bind(("127.0.0.1", 0))
            port = free.getsockname()[1]
        self.url, self.password = f"http://127.0.0.1:{port}", secrets.token_hex(16)
        self.log = open(folder / f"{name}.log", "wb")
        self.process = subprocess.Popen(
            [program, "start", "--no-banner", "--log", "warn", "--bind", f"127.0.0.1:{port}", "memory"],
            env={**os.environ, "SURREAL_USER": "root", "SURREAL_PASS": self.password}, stdout=self.log, stderr=self.log)
        for _ in range(300):
            try:
                urllib.request.urlopen(f"{self.url}/health", timeout=5).close()
                return
            except OSError:
                if self.process.poll() is not None:
                    break
                time.sleep(0.1)
        self.stop()
        raise RuntimeError(f"{program} did not start: " + Path(self.log.name).read_text(errors="replace")[-2000:])

    def run(self, text):
        login = b64encode(f"root:{self.password}".encode()).decode()
        request = urllib.request.Request(f"{self.url}/sql", text.encode(), {
            "Accept": "application/json", "Authorization": f"Basic {login}", "Surreal-NS": "acme", "Surreal-DB": "main"})
        with urllib.request.urlopen(request, timeout=60) as answer:
            answers = json.loads(answer.read())
        for answer in answers:
            if answer["status"] != "OK":
                raise RuntimeError(answer)
        return [answer["result"] for answer in answers]

    def stop(self):
        self.process.kill()
        self.process.wait()
        self.log.close()


# The same on both: every kind of value, and ids of every kind, some of which
# print alike. Read two at a time, so a page starts after each kind of id.
SAME = r"""
CREATE partner:aa1 SET name = 'first', created_at = d'2026-01-01T03:00:00+03:00', owner = partner:bb2, kind = type::table('partner');
CREATE partner:bb2 SET name = 'second', price = 1.50dec, weight = 1.5, tags = [1, 'x', NULL], days = {1, 2}, wait = 1h30m;
CREATE partner:cc3 SET name = 'third', lines = [{ price: 10dec }, { price: 20dec }];
CREATE partner:dd4 SET kind = 'partner';
CREATE odd:1; CREATE odd:`1`; CREATE odd:-5; CREATE odd:`-5`; CREATE odd:[1]; CREATE odd:[1f]; CREATE odd:[1dec];
CREATE odd:`a\`b\\c`; CREATE odd:`a b
c`; CREATE odd:['it\'s', 2.5, d'2026-01-01T00:00:00.5Z', odd:1, NONE, NULL, true, 1h];
CREATE odd:{ a: 1, "b \" c": [2] }; CREATE odd:u'018e0000-0000-7000-8000-000000000000'; CREATE odd:`☃`;
CREATE odd:01ARZ3NDEKTSV4RRFFQ69G5FAV; CREATE odd:place SET at = (1.0, 2.0), span = 1..5;
DEFINE TABLE `an empty table`;
"""


class Servers(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        a = os.environ.get("SURREAL") or subprocess.run(
            [str(HERE.parent / "surreal-pinned.sh")], check=True, stdout=subprocess.PIPE, text=True).stdout.strip()
        cls.programs = {"a": a, "b": os.environ.get("SURREAL_B") or a}

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.servers = []
        for name, program in self.programs.items():
            server = Running(program, self.folder, name)
            self.addCleanup(server.stop)
            self.servers.append(server)
            server.run("DEFINE NAMESPACE acme;")
            server.run("DEFINE DATABASE main;")
            server.run(SAME)

    def compare(self, *options, a_password=None):
        a, b = self.servers
        login = self.folder / "b.login"
        login.write_text(f"root\n{b.password}\n")
        env = {k: v for k, v in os.environ.items() if not k.startswith(("COMPARE_", "XLARGE_DB_"))}
        done = subprocess.run([sys.executable, str(TOOL), a.url, b.url, "--page", "2", "--login-b", str(login), *options],
                              env={**env, "COMPARE_A_PASS": a_password or a.password},
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=120)
        for server in self.servers:
            self.assertNotIn(server.password, done.stdout)
        return done.returncode, done.stdout.splitlines()

    def holds(self):
        """What each server has, to see that a comparison left it alone."""
        held = []
        for server in self.servers:
            root, *rest = server.run("INFO FOR ROOT; INFO FOR NS; INFO FOR DB; SELECT * FROM partner, odd;")
            held.append((root["namespaces"], root["users"], rest))
        return held

    def test_export_writers(self):
        paths = []
        for server in self.servers:
            login = b64encode(f"root:{server.password}".encode()).decode()
            request = urllib.request.Request(f"{server.url}/export", headers={
                "Authorization": f"Basic {login}", "Surreal-NS": "acme", "Surreal-DB": "main"})
            with urllib.request.urlopen(request, timeout=60) as answer:
                rows = answer.read().decode()
            path = self.folder / f"{len(paths)}.xlarge"
            path.write_text(json.dumps(dict(format="xlarge-takeout/2", tenant="acme", rows=rows, files=0)))
            paths.append(path)
        result = subprocess.run([sys.executable, TOOL, *paths], text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("3 tables, 19 records in A, 19 in B", result.stdout)

    def test_definition_changes_without_record_changes(self):
        self.servers[1].run("""
            DEFINE FIELD another ON partner TYPE option<string>;
            DEFINE INDEX named ON partner FIELDS name;
            DEFINE EVENT observe ON partner WHEN false THEN { THROW 'PRIVATE'; };
            DEFINE FUNCTION fn::check() { RETURN 'PRIVATE'; };
        """)
        status, said = self.compare()
        self.assertEqual((status, said[-1]), (1, "differences: 4"), said)
        for key in ("another", "named", "observe", "check"):
            self.assertTrue(any(key in line and "only in B" in line for line in said), said)
        self.assertNotIn("PRIVATE", "\n".join(said))

    def test_the_same_data_is_no_difference_and_nothing_is_written(self):
        before = self.holds()
        status, said = self.compare()
        self.assertEqual((status, said[-1]), (0, "no difference"), said)
        self.assertIn("acme/main partner: A 4, B 4", said)
        self.assertIn("acme/main odd: A 15, B 15", said)
        self.assertIn("acme/main an empty table: A 0, B 0", said)
        self.assertEqual(self.holds(), before)

    def test_three_planted_differences_are_the_three_found(self):
        b = self.servers[1]
        b.run("DELETE partner:aa1;")
        b.run("UPDATE partner:cc3 SET lines[1].price = 21dec;")
        b.run("UPDATE partner:dd4 SET kind = type::table('partner');")
        before = self.holds()
        status, said = self.compare()
        self.assertEqual(status, 1, said)
        start = said.index("acme/main partner: A 4, B 3")
        self.assertEqual(said[start + 1:], [
            "  different partner:cc3", "      lines[1].price: changed",
            "  different partner:dd4", "      kind: string in A, table in B",
            "  missing   partner:aa1",
            "3 tables, 19 records in A, 18 in B", "differences: 3"])
        self.assertFalse([line for line in said[:start] if line.startswith(" ")], said)
        self.assertEqual(self.holds(), before)

    def test_what_one_side_lacks_altogether_is_a_difference(self):
        a, b = self.servers
        a.run("DEFINE DATABASE second;")
        b.run("CREATE later:one;")
        status, said = self.compare()
        self.assertEqual((status, said[-1]), (1, "differences: 3"), said)
        self.assertIn("database acme/second: only in A", said)
        self.assertIn("table acme/main later: only in B", said)
        self.assertIn("  extra     later:one", said)

    def test_new_only_lists_what_b_has_and_a_does_not(self):
        a, b = self.servers
        a.run("CREATE partner:gone SET created_at = d'2026-12-13T10:00:00Z';")
        b.run("""CREATE partner:late SET created_at = d'2026-12-13T12:00:00+03:00';
                 CREATE partner:early SET created_at = d'2026-12-13T08:59:59Z';
                 CREATE partner:unsaid; UPDATE partner:bb2 SET name = 'updated';""")
        status, said = self.compare("--new-only", "2026-12-13T09:00:00Z")
        self.assertEqual(status, 1, said)
        self.assertEqual(said[2:], [
            "acme/main partner: A 5, B 7",
            "  new       partner:late  made 2026-12-13T09:00:00Z",
            "  new       partner:unsaid  does not say when it was made",
            "3 tables, 20 records in A, 22 in B",
            "3 records in B and not in A, 2 of them listed above",
            "1 not listed: made before the moment given, so A has lost or deleted them"])

    def test_a_record_the_server_cannot_send_is_not_passed_over(self):
        for server in self.servers:
            server.run("CREATE partner:rule SET pattern = /a+/;")
        status, said = self.compare()
        self.assertEqual((status, said[-1]), (2, "comparison incomplete, unreadable records: 1"), said)
        self.assertIn("acme/main partner: A 5, B 5", said)
        at = said.index("  different partner:rule")
        self.assertEqual(said[at + 1], "      the server cannot send this record: A and B")

    def test_a_refused_login_is_not_an_answer(self):
        status, said = self.compare(a_password="wrong")
        self.assertEqual(status, 2, said)
        self.assertIn("the login was refused", said[-1])


if __name__ == "__main__":
    unittest.main()
