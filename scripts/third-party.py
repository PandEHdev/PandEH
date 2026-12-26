"""Writes THIRD-PARTY-LICENSES.txt: the libraries and fonts built into pandeh.exe, with
their copyright notices and license texts, read from the sources cargo has downloaded.

    python scripts/third-party.py

Run it after changing a dependency (a test in crates/app says when the file is out of date).
"""
import json, os, re, subprocess, sys

root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TARGET = "x86_64-pc-windows-msvc"  # what the release is built for
FILES = re.compile(r"(?i)^((un)?licen[cs]e|copying|copyright|notice|patents)")
# Where a library keeps the code of others it builds in.
INSIDE = {"libwebp-sys": ["vendor"], "ring": ["third_party/fiat"], "epaint_default_fonts": ["fonts"]}
FONT_TEXTS = re.compile(r"(?i)\.txt$")

meta = json.loads(subprocess.run(
    ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", TARGET],
    cwd=root, check=True, capture_output=True).stdout)
packages = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
todo = [i for i in meta["workspace_members"] if packages[i]["name"] == "pandeh"]
seen = set()
while todo:
    i = todo.pop()
    if i in seen:
        continue
    seen.add(i)
    # Ordinary dependencies only: what is used for tests or to build is not in the program.
    todo += [d["pkg"] for d in nodes[i]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
used = sorted((packages[i] for i in seen if packages[i]["source"]), key=lambda p: (p["name"].lower(), p["version"]))


def read(path):
    text = open(path, encoding="utf-8", errors="replace").read().lstrip("\ufeff")
    return "\n".join(l.rstrip() for l in text.replace("\r\n", "\n").replace("\f", "\n").split("\n")).strip("\n")


def own_files(p):
    """The license files of a package, by the text's name."""
    folder = os.path.dirname(p["manifest_path"])
    names = [f for f in sorted(os.listdir(folder)) if FILES.match(f) and os.path.isfile(os.path.join(folder, f))]
    out = []
    # Offered under a choice of licenses: MIT where it is one of them.
    choice = " OR " in (p["license"] or "").replace("/", " OR ") and " AND " not in p["license"]
    mit = [f for f in names if re.search(r"(?i)mit", f)]
    if choice and mit:
        names = mit + [f for f in names if re.match(r"(?i)notice|copyright", f) and f not in mit]
    for f in names:
        text = read(os.path.join(folder, f))
        # The other choice beside a license that asks less (self_cell: Apache-2.0 or GPL-2.0).
        if not re.match(r"\s*GNU GENERAL PUBLIC LICENSE", text):
            out.append(text)
    for sub in INSIDE.get(p["name"], []):
        d = os.path.join(folder, sub)
        found = [f for f in sorted(os.listdir(d)) if (FONT_TEXTS if sub == "fonts" else FILES).search(f)]
        assert found, (p["name"], sub)
        out += [f"[{sub}/{f}]\n\n" + read(os.path.join(d, f)) for f in found]
    return out


def split(text):
    """An MIT text as (its copyright lines, the rest), so that the rest is printed once."""
    if "Permission is hereby granted, free of charge" not in text or text.startswith("["):
        return "", text
    head, tail = text.split("Permission is hereby granted, free of charge", 1)
    if tail.count("Permission is hereby granted") or len(head) > 1500:
        return "", text
    lines = [l.strip() for l in head.split("\n") if l.strip() and not re.fullmatch(r"(?i)[#\s]*(the )?(mit|expat) licen[cs]e( \(mit\)| \(expat\))?:?", l.strip())]
    return "\n".join(lines), "Permission is hereby granted, free of charge" + tail


def key(text):
    return re.sub(r"[\W_]+", " ", text).strip().lower()


std = {}  # a license's plain text, for packages that bring no file
groups, order = {}, []


def add(p, notice, body):
    k = key(body)
    if k not in groups:
        groups[k] = (body, [])
        order.append(k)
    if (p, notice) not in groups[k][1]:
        groups[k][1].append((p, notice))


texts = {p["id"]: own_files(p) for p in used}
for p in used:
    for t in texts[p["id"]]:
        n, b = split(t)
        if n and "MIT" not in std:
            std["MIT"] = b
        if re.match(r"\s*Apache License\s+Version 2\.0", t) and "Apache-2.0" not in std:
            std["Apache-2.0"] = t
        if t.startswith("Boost Software License") and "BSL-1.0" not in std:
            std["BSL-1.0"] = t
        if p["name"] == "alloc-no-stdlib":
            std["BSD-3-Clause"] = t  # by the same authors as alloc-stdlib, which has none

for p in used:
    label = f"{p['name']} {p['version']}"
    found = texts[p["id"]]
    for t in found:
        add(label, *split(t))
    if not [t for t in found if not t.startswith("[")]:
        # No license file of its own: the text its license names, with its authors.
        by = ", ".join(re.sub(r"\s*<.*?>", "", a) for a in p["authors"]) or f"the {p['name']} authors"
        lic = p["license"]
        which = next((l for l in ("MIT", "Apache-2.0", "BSL-1.0", "BSD-3-Clause") if l in lic), None)
        if which not in std:
            sys.exit(f"no license text for {label} ({lic})")
        add(label, f"Copyright (c) {by}", std[which])

out = ["""Third-party software in PandEH

PandEH's own license is in LICENSE. The program is built with the free software below, whose
authors we thank. It is listed with its license and, further down, its copyright notices and
license texts. (Made by scripts/third-party.py from the libraries' own sources.)

Besides these, the program contains:

- the Rust standard library, by the Rust Project's contributors (MIT or Apache-2.0),
  https://www.rust-lang.org
- SQLite, in libsqlite3-sys, which its authors placed in the public domain,
  https://sqlite.org
- libwebp, in libwebp-sys, by Google and its contributors (BSD-3-Clause),
  https://developers.google.com/speed/webp
- the fonts Ubuntu Light, Hack, Noto Emoji and emoji-icon-font, in epaint_default_fonts


LIBRARIES
"""]
w = max(len(f"{p['name']} {p['version']}") for p in used)
wl = max(len(p["license"] or "") for p in used if len(p["license"] or "") < 44)
for p in used:
    out.append(f"{p['name'] + ' ' + p['version']:<{w}}  {p['license'] or 'see its text below':<{wl}}  {p['repository'] or 'https://crates.io/crates/' + p['name']}")
for k in order:
    body, who = groups[k]
    out.append("\n\n" + "=" * 90 + "\n")
    bare = [n for n, c in who if not c]
    if bare:
        out.append("\n".join(re.findall(r".{1,88}(?:, |$)", ", ".join(bare))).replace(", \n", ",\n") + "\n")
    # The same copyright line for several (a project's crates): said once.
    by = {}
    for n, c in who:
        if c:
            by.setdefault(c, []).append(n)
    for c, names in by.items():
        out.append("\n".join(re.findall(r".{1,88}(?:, |$)", ", ".join(names))).replace(", \n", ",\n"))
        out.append("\n".join("    " + l for l in c.split("\n")) + "\n")
    out.append("-" * 90 + "\n\n" + body)
text = "\n".join(out).rstrip() + "\n"
text = "\n".join(l.rstrip() for l in text.split("\n"))
with open(os.path.join(root, "THIRD-PARTY-LICENSES.txt"), "w", encoding="utf-8", newline="\n") as f:
    f.write(text)
print(f"{len(used)} libraries, {len(order)} texts, {len(text) // 1024} KB")
