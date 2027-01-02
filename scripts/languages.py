#!/usr/bin/env python3
"""How much of the interface each language has, as far as the source tells.

usage: scripts/languages.py [--missing CODE] [--write]

Compares every lang/CODE.tsv with the strings src/ shows and prints a table. Fails on rows that
would show wrong: a broken placeholder, a date without its parts, an empty translation, or a key
src/ no longer has.

--missing CODE  also lists the strings CODE leaves in English
--write         puts the table in lang/README.md

The strings are those given to tr, tf!, fill and date, and those any catalog translates: text kept
in a table in the source and translated later is only known by its rows. Text that never goes
through these shows in English everywhere and isn't counted. lang/reviewed.tsv lists the languages
a native speaker has read through.
"""

import argparse
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
LANG = ROOT / "lang"
TOKEN = re.compile(
    r"""//[^\n]*|/\*.*?\*/"""
    r"""|\bb?r(?P<hashes>\#*)"(?P<raw>.*?)"(?P=hashes)"""
    r"""|\bb?"(?P<text>(?:[^"\\]|\\.)*)"|"(?P<plain>(?:[^"\\]|\\.)*)\""""
    r"""|'(?:\\.[^']*|[^\\'])'""",
    re.S,
)
MARK = re.compile("\0(\\d+)\0")
TESTS = re.compile(r"#\[cfg\(test\)\]")
CALL = re.compile(r"(?<![.\w])(tr|tf!|fill|date)\(")
NAME = re.compile(r"\{(\w+)\}")
PART = re.compile(r"%-?[a-zA-Z]")
BEGIN, END = "<!-- table -->", "<!-- /table -->"


def closing(code, at):
    """Where the bracket at `at` closes."""
    depth = 0
    for i in range(at, len(code)):
        if code[i] in "([{":
            depth += 1
        elif code[i] in ")]}":
            depth -= 1
            if depth == 0:
                return i
    return len(code)


def without_tests(code):
    """The code without what only tests have."""
    while found := TESTS.search(code):
        end = re.compile(r"[{;]").search(code, found.end())
        stop = len(code) if not end else end.start() if end[0] == ";" else closing(code, end.start())
        code = code[: found.start()] + code[stop + 1 :]
    return code


def source(files):
    """The string literals outside tests, and those that are surely shown translated."""
    literals, shown = set(), set()
    for path in files:
        if path.name == "tests.rs":
            continue
        strings = []

        def mark(token):
            groups = token.groupdict()
            words = next((groups[g] for g in ("raw", "text", "plain") if groups[g] is not None), None)
            if words is None:
                return " "
            if groups["raw"] is None:
                words = re.sub(r"\\\n\s*", "", words).replace('\\"', '"')
            strings.append(words)
            return f"\0{len(strings) - 1}\0"

        code = without_tests(TOKEN.sub(mark, path.read_text(encoding="utf-8")))
        literals.update(strings[int(m[1])] for m in MARK.finditer(code))
        for call in CALL.finditer(code):
            given = code[call.end() : closing(code, call.end() - 1)]
            if call[1] in ("tf!", "fill"):
                given = given.split(",", 1)[0]
            found = [strings[int(m[1])] for m in MARK.finditer(given)]
            # Without words, like "%H:%M", there is nothing to translate.
            words = [s for s in found if re.search(r"[^\W\d_]", PART.sub("", NAME.sub("", s)))]
            shown.update(s for s in words if call[1] != "date" or "%" in s)
    return literals, shown


def catalog(path, problem):
    """A file's rows; what is wrong with single ones goes to `problem`."""
    rows = {}
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        where = f"{path.name}:{number}"
        english, tab, own = line.partition("\t")
        if not tab:
            problem(f"{where}: no tab in {line!r}")
            continue
        if english in rows:
            problem(f"{where}: a second row for {english!r}")
        rows[english] = own
        if not own.strip():
            problem(f"{where}: nothing for {english!r}")
        if sorted(NAME.findall(english)) != sorted(NAME.findall(own)):
            problem(f"{where}: other placeholders than {english!r}: {own!r}")
        if PART.search(english) and not PART.search(own):
            problem(f"{where}: a date without its parts: {own!r}")
        if english.count("\\n") != own.count("\\n"):
            problem(f"{where}: other line breaks than {english!r}")
    return rows


def main():
    options = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    options.add_argument("--missing", metavar="CODE")
    options.add_argument("--write", action="store_true")
    options = options.parse_args()

    problems = []
    files = sorted(LANG.glob("*.tsv"))
    files = {path.stem: path for path in files if path.stem != "reviewed"}
    if options.missing and options.missing not in files:
        sys.exit(f"no lang/{options.missing}.tsv")
    reviews = (LANG / "reviewed.tsv").read_text(encoding="utf-8").splitlines()
    reviews = [line.split("\t") for line in reviews if line.strip() and not line.startswith("#")]
    reviewed = {row[0]: " ".join(row[1:]) for row in reviews}
    problems += [f"reviewed.tsv: no lang/{code}.tsv" for code in reviewed if code not in files]

    literals, shown = source(sorted((ROOT / "src").rglob("*.rs")))
    catalogs = {code: catalog(path, problems.append) for code, path in files.items()}
    for code, rows in catalogs.items():
        problems += [f"{code}.tsv: not in the source: {english!r}" for english in rows if english not in literals]
    strings = shown.union(*catalogs.values()) & literals

    table = [
        "| Language | Translated | Missing | Same as English | Of the known strings | Read by a native speaker |",
        "| --- | ---: | ---: | ---: | ---: | --- |",
    ]
    for code, rows in catalogs.items():
        have = {english for english in rows if english in strings}
        same = sum(rows[english] == english for english in have)
        # Cut, not rounded: 100 % means all of them.
        covered = 1000 * len(have) // max(len(strings), 1) / 10
        review = reviewed.get(code, "not yet")
        table.append(f"| {code} | {len(have) - same} | {len(strings) - len(have)} | {same} | {covered:.1f} % | {review} |")
    table = "\n".join(table)
    print(f"{len(strings)} strings\n\n{table}")

    if options.missing:
        print(f"\nIn English in {options.missing}:")
        print("\n".join(sorted(strings - catalogs[options.missing].keys())))
    if options.write:
        readme = LANG / "README.md"
        before, _, rest = readme.read_text(encoding="utf-8").partition(BEGIN)
        after = rest.partition(END)[2]
        readme.write_text(f"{before}{BEGIN}\n{len(strings)} strings:\n\n{table}\n{END}{after}", encoding="utf-8")
    if problems:
        print(f"\n{len(problems)} problems:", *problems, sep="\n", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
