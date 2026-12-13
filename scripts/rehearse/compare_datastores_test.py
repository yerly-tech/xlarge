#!/usr/bin/env python3
"""The tests of compare-datastores: `just test-compare-datastores`.

`Values` and `Reading` need nothing. `Servers` starts two in-memory servers of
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
CREATE partner:ada SET name = 'Ada', created_at = d'2026-01-01T03:00:00+03:00', owner = partner:bob, kind = type::table('partner');
CREATE partner:bob SET name = 'Bob', price = 1.50dec, weight = 1.5, tags = [1, 'x', NULL], days = {1, 2}, wait = 1h30m;
CREATE partner:cem SET name = 'Cem', lines = [{ price: 10dec }, { price: 20dec }];
CREATE partner:dee SET kind = 'partner';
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
        b.run("DELETE partner:ada;")
        b.run("UPDATE partner:cem SET lines[1].price = 21dec;")
        b.run("UPDATE partner:dee SET kind = type::table('partner');")
        before = self.holds()
        status, said = self.compare()
        self.assertEqual(status, 1, said)
        start = said.index("acme/main partner: A 4, B 3")
        self.assertEqual(said[start + 1:], [
            "  different partner:cem", "      lines[1].price: changed",
            "  different partner:dee", "      kind: string in A, table in B",
            "  missing   partner:ada",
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
                 CREATE partner:unsaid; UPDATE partner:bob SET name = 'Robert';""")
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
        self.assertEqual((status, said[-1]), (1, "differences: 1"), said)
        self.assertIn("acme/main partner: A 5, B 5", said)
        at = said.index("  different partner:rule")
        self.assertEqual(said[at + 1], "      the server cannot send this record: A and B")

    def test_a_refused_login_is_not_an_answer(self):
        status, said = self.compare(a_password="wrong")
        self.assertEqual(status, 2, said)
        self.assertIn("the login was refused", said[-1])


if __name__ == "__main__":
    unittest.main()
