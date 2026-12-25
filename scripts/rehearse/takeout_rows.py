"""Stream the rows of tenant::export_to. Never execute SurrealQL from a backup."""

import json
import re
from decimal import Decimal

CHUNK = 65536


def rows(source):
    # The entire database is one JSON string in the first line. Decode slices
    # ending between escapes, then validate the rest of the header and file count.
    prefix = source.readline(CHUNK)
    start = re.search(r',\s*"rows"\s*:\s*"', prefix)
    if not start:
        raise ValueError("missing rows")
    header, buf = prefix[:start.end()], prefix[start.end():]
    while True:
        # A backslash and its escaped character are indivisible. Leave incomplete
        # escapes (including unicode escapes) for the next chunk.
        pos = 0
        for match in re.finditer(r'\\(?:u[0-9A-Fa-f]{4}|[^u])|"|\\', buf):
            if match[0] == '"':
                yield json.loads('"' + buf[:match.start()] + '"')
                rest = buf[match.start():]
                if not rest.endswith("\n"):
                    rest += source.readline(CHUNK)
                meta = json.loads(header + rest)
                if meta["format"] != "xlarge-takeout/2" or not meta["tenant"]:
                    raise ValueError("wrong format")
                count = 0
                pending = False
                while block := source.read(CHUNK):
                    count += block.count("\n")
                    pending = not block.endswith("\n")
                if count + pending != meta["files"]:
                    raise ValueError("incomplete takeout")
                return
            if match[0] == "\\":
                pos = match.start()
                break
        else:
            pos = len(buf)
        yield json.loads('"' + buf[:pos] + '"')
        more = source.readline(CHUNK)
        if not more:
            raise ValueError("unfinished rows")
        buf = buf[pos:] + more


# The export writer emits quoted strings, identifiers and -- section banners.
# Keep the last token until the next chunk, even in the middle of a quoted id.
TOKEN = re.compile(r"""\s+|--[^\n]*|'(?:\\.|[^'\\])*'|"(?:\\.|[^"\\])*"|"""
                   r"""`(?:\\.|[^`\\])*`|⟨(?:\\.|[^⟩\\])*⟩|[^\s{}\[\]():,;'`"⟨]+|[{}\[\]():,;]""", re.S)


def tokens(source):
    buf = ""
    for chunk in rows(source):
        buf += chunk
        pos = 0
        while (match := TOKEN.match(buf, pos)) and match.end() < len(buf):
            pos = match.end()
            if not match[0].isspace() and not match[0].startswith("--"):
                yield match[0]
        buf = buf[pos:]
    if buf.strip() == ";":
        yield ";"
    elif buf.strip() and not buf.startswith("--"):
        raise ValueError("unfinished token")


def name(token):
    if token[0] in "'`\"⟨":
        return re.sub(r"\\([\\'`\"⟩])", r"\1", token[1:-1])
    return token


UNITS = dict(ns=1, us=1000, µs=1000, ms=10**6, s=10**9, m=60*10**9,
             h=3600*10**9, d=86400*10**9, w=604800*10**9, y=31536000*10**9)
PART = re.compile(r"(\d+)(ns|us|µs|ms|s|m|h|d|w|y)")


def duration(token):
    if re.fullmatch(f"(?:{PART.pattern})+", token):
        return sum(int(n) * UNITS[unit] for n, unit in PART.findall(token))
    return None


def representation(a, b):
    """Only unquoted, explicitly typed scalar literals can change spelling."""
    for plain, typed in ((a, b), (b, a)):
        if (re.fullmatch(r"[A-Za-z_]\w*", plain) and plain not in ("true", "false", "NONE", "NULL")
                and typed == f"type : : table ( '{plain}' )"):
            return "table spelling"
    if (re.fullmatch(r"-?\d+(?:\.\d+)?dec", a) and re.fullmatch(r"-?\d+(?:\.\d+)?dec", b)
            and Decimal(a[:-3]) == Decimal(b[:-3])):
        return "decimal spelling"
    if duration(a) is not None and duration(a) == duration(b):
        return "duration spelling"
    return None


class Scalar(str):
    """Raw SurrealQL, distinct from CBOR strings."""


class Reader:
    """The restricted statement shapes emitted by the two export writers."""

    def __init__(self, source, none):
        self.none = none
        self.stream = tokens(source)
        self.head = next(self.stream, None)
        self.following = next(self.stream, None)

    def take(self, expected=None):
        token = self.head
        if token is None or (expected and token != expected):
            raise ValueError("unexpected token")
        self.head, self.following = self.following, next(self.stream, None)
        return token

    def group(self, end):
        parts = []
        pairs = {"(": ")", "[": "]", "{": "}"}
        while self.head != end:
            token = self.take()
            parts.append(token)
            if token in pairs:
                parts.extend(self.group(pairs[token]))
            elif token in (")", "]", "}"):
                raise ValueError("unbalanced group")
        parts.append(self.take(end))
        return parts

    def value(self):
        if self.head == "{":
            self.take()
            if self.head != "}" and self.following != ":":
                # The writer emits sets in sorted order, inside braces too.
                return Scalar("{ " + " ".join(self.group("}")))
            obj = {}
            while self.head != "}":
                key = name(self.take())
                self.take(":")
                if key in obj:
                    raise ValueError("duplicate field")
                obj[key] = self.value()
                if self.head != "}":
                    self.take(",")
            self.take()
            return obj
        if self.head == "[":
            self.take()
            items = []
            while self.head != "]":
                items.append(self.value())
                if self.head != "]":
                    self.take(",")
            self.take()
            return items
        # Preserve typed literals, including record references and compound keys.
        parts = []
        atoms = 0
        while self.head not in (",", "}", "]"):
            token = self.take()
            atoms += 1
            if token == ";":
                raise ValueError("unfinished record")
            parts.append(token)
            if token in ("[", "{", "("):
                parts.extend(self.group({"[": "]", "{": "}", "(": ")"}[token]))
        if not parts:
            raise ValueError("empty value")
        if len(parts) >= 3 and parts[1] == ":" and parts[2] != ":":
            # An id is one key (possibly a group or a UUID literal). Never
            # let a missing comma turn the next field into part of the id.
            if atoms != 3 and not (atoms == 4 and parts[2] == "u" and parts[3][0] in "'\""):
                raise ValueError("invalid record key")
            return Reference(name(parts[0]), "".join(parts[2:]))
        return self.none if parts == ["NONE"] else Scalar(" ".join(parts))

    def read(self, record, define):
        while self.head:
            statement = self.take()
            if statement == "INSERT":
                if self.head == "RELATION":
                    self.take()
                self.take("[")
                while self.head != "]":
                    obj = self.value()
                    if not isinstance(obj, dict) or not isinstance(obj.get("id"), Reference):
                        raise ValueError("missing record id")
                    record(obj)
                    if self.head != "]":
                        self.take(",")
                self.take()
                self.take(";")
            elif statement == "DEFINE":
                kind = self.take().lower()
                if kind not in ("table", "field", "index", "event", "function", "param", "analyzer", "sequence"):
                    raise ValueError("unknown definition")
                if self.head == "OVERWRITE":
                    self.take()
                body = self.group(";")
                table = ""
                if kind in ("field", "index", "event"):
                    on = body.index("ON")
                    table = name(body[on + 2 if body[on + 1] == "TABLE" else on + 1])
                    key = "".join(body[:on])
                elif kind == "function":
                    key = "".join(body[:body.index("(")])
                else:
                    key = name(body[0])
                define(table, kind, key, body)
            elif statement in ("OPTION", "BEGIN", "COMMIT"):
                if statement == "OPTION":
                    self.take("IMPORT")
                elif self.head == "TRANSACTION":
                    self.take()
                self.take(";")
            else:
                raise ValueError("unsupported statement")


class Reference:
    def __init__(self, table, key):
        self.table = table
        self.key = key

    def __str__(self):
        # A numeric string id and a numeric id are distinct.
        key = self.key
        if key.startswith(("`", "⟨")):
            key = "`" + name(key).replace("\\", "\\\\").replace("`", "\\`") + "`"
        elif re.fullmatch(r"[\w]+", key) and not key.isdecimal():
            key = "`" + key + "`"
        return f"{self.table}:{key}"
