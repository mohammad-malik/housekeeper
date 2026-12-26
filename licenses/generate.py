#!/usr/bin/env python3
"""Write THIRD-PARTY-LICENSES.txt: the credits for everything inside the Linux x86_64 program.

    python3 licenses/generate.py            write the file
    python3 licenses/generate.py --check    fail if the file is out of date

Run it where Housekeeper is built, after any change to Cargo.lock or the Rust version.
It needs cargo, rustc and the crates' source, which `cargo build` has already downloaded.
It never uses the network and never guesses: a crate with no licence text stops it, until
the text is saved in licenses/upstream/<crate>-<version>/ with its address in SOURCE.
A line in SOURCE that starts with # is a note for the reader.
"""

import html
import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
UPSTREAM = ROOT / "licenses/upstream"
OUT = ROOT / "THIRD-PARTY-LICENSES.txt"
TARGET = "x86_64-unknown-linux-gnu"

# Where a crate offers a choice, the first of these that it offers, and has the text of, is used.
PREFER = ["MIT", "Apache-2.0", "ISC", "BSD-3-Clause", "BSD-2-Clause", "Zlib", "0BSD", "BSL-1.0", "Unlicense", "Apache-2.0 WITH LLVM-exception"]
# Licences accepted where there is no choice. Anything else stops the script, for a person to look at.
ACCEPT = set(PREFER) | {"Unicode-3.0", "CC0-1.0", "MPL-2.0"}

# How to tell a licence from its text.
MARKS = {
    "MIT": r"permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files",
    "Apache-2.0": r"apache license,? version 2\.0, january 2004",
    "Apache-2.0 WITH LLVM-exception": r"llvm exceptions to the apache 2\.0 license",
    "ISC": r"permission to use, copy, modify, and(/or)? distribute this software for any purpose with or without fee is hereby granted, provided that",
    "0BSD": r"permission to use, copy, modify, and(/or)? distribute this software for any purpose with or without fee is hereby granted\.",
    "BSD-3-Clause": r"redistribution and use in source and binary forms.*(neither the names?|may not be used to endorse|be used to endorse)",
    "BSD-2-Clause": r"redistribution and use in source and binary forms",
    "Zlib": r"the origin of this software must not be misrepresented",
    "BSL-1.0": r"boost software license",
    "Unlicense": r"this is free and unencumbered software released into the public domain",
    "Unicode-3.0": r"unicode license v3",
    "CC0-1.0": r"cc0 1\.0 universal|creative commons legal code",
    "MPL-2.0": r"mozilla public license,? version 2\.0",
    "GPL-2.0-only": r"gnu general public license version 2",
}

# No licence text exists in the crate, or in its repository at any version. The crate says
# "MIT/Apache-2.0"; the Apache licence is a fixed text with no names to fill in.
STANDARD_TEXT = {"mac-0.1.1": "Apache-2.0"}

# Code and data a crate took from another project without carrying that project's notice:
# the crate, what it took, whose it is, the licence, and the folder in licenses/upstream.
# Found by searching the crates' source for words such as "ported from".
BORROWED = [
    ("gpui-component", "colours from shadcn/ui", "Copyright (c) 2023 shadcn", "MIT", "shadcn-ui"),
    ("zmij", "a port of zmij for C++", "Copyright (c) 2025 Victor Zverovich", "MIT", "zmij-cpp"),
    ("lyon_geom", "code ported from paper.js", "Copyright (c) 2011 - 2016 Juerg Lehni & Jonathan Puckey", "MIT", "paper.js"),
    ("skrifa", "a table from Skia", "Copyright 2013 Google Inc.", "BSD-3-Clause", "skia"),
    ("image-webp", "code from libwebp", "Copyright 2010, 2015 Google Inc.", "BSD-3-Clause", "libwebp"),
    ("resvg", "blur code based on gaussianiir", "Copyright (c) 2011 Pascal Getreuer", "BSD-2-Clause", "gaussianiir"),
    ("resvg", "blur code based on fastblur", "By Felix Schütt, from code by Ivan Kutskir", "MIT", "fastblur"),
    ("num-bigint-dig", "number code based on Go", "Copyright 2009, 2016 The Go Authors", "BSD-3-Clause", "go"),
    ("kurbo", "curve conversion ported from cu2qu, part of fonttools", "Copyright 2015 Google Inc.", "Apache-2.0", "cu2qu"),
    ("kurbo", "shape measuring code from fonttools", "Copyright (c) 2017 Just van Rossum", "MIT", "fonttools"),
    ("bstr", "a UTF-8 decoder", "Copyright (c) 2008-2009 Bjoern Hoehrmann", "MIT", "hoehrmann-utf8"),
    ("gpui-base", "a changed copy of html5minify", "By Martin Gallagher", "MIT", "html5minify"),
    ("hyper-rustls", "code from hyper-tls", "Copyright (c) 2017 Sean McArthur", "MIT", "hyper-tls"),
    ("gpui-pre-http-client", "code from isahc", "Copyright (c) 2019 Stephen M. Coakley", "MIT", "isahc"),
    ("oo7", "a function from librespot", "Copyright (c) 2015 Paul Lietar", "MIT", "librespot"),
    ("jiff-core", "date code based on the Neri-Schneider algorithms", "Copyright (c) 2022 Cassio Neri and Lorenz Schneider", "MIT", "neri-schneider"),
    ("open", "code from Alacritty", "The Alacritty Project", "Apache-2.0", "alacritty"),
    ("gpui-pre-linux", "a function from winit", "The winit contributors", "Apache-2.0", "winit"),
]

# Folders that are not compiled into the program.
SKIP_DIRS = {"tests", "test", "examples", "example", "benches", "bench", "fuzz", "doc", "docs", "fonts", "test_fonts",
             "test-conf", "testing-tools", "compare", "html5lib-tests", "xml5lib-tests", "target"}
SKIP_IN_CRATE = {
    # The bundled FreeType is only built when the system has none, and it is not in the program.
    "freetype-sys": {"freetype2"},
    # Of these only blur.xml is in the program; see special_terms().
    "wayland-protocols-plasma": {"plasma-wayland-protocols"},
}
SOURCE_FILES = {".rs", ".c", ".h", ".cc", ".cpp", ".s", ".pl", ".inl", ".wgsl", ".xml", ".txt", ".scm"}
LICENCE_FILE = re.compile(r"(?i)^(un)?(licen[cs]e|copying|copyright|notice|patents)([._-]|$)")
COPYRIGHT = re.compile(r"(?i)(copyright\s*(\(c\)|©|[12]\d{3}|by )|SPDX-FileCopyrightText|©\s*[12]\d{3})")
GRANT = re.compile(r"(?i)permission (is|to use)|redistribution and use|redistributions? of source|freely (granted|distribut)|without restriction|public domain")


def run(*cmd):
    return subprocess.run(cmd, cwd=ROOT, check=True, capture_output=True, text=True).stdout


def die(msg):
    sys.exit(f"generate.py: {msg}")


def read(path):
    return path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").replace("\f", "\n")


def flat(text):
    """The words only, so the same text laid out differently compares equal."""
    return " ".join(re.sub(r"(?m)^\s*(//+!?|[*#;%]+)", " ", text).lower().split())


def tidy(text):
    lines = [line.rstrip() for line in text.expandtabs(4).strip("\n").split("\n")]
    pad = min((len(line) - len(line.lstrip()) for line in lines if line), default=0)
    return re.sub(r"\n{3,}", "\n\n", "\n".join(line[pad:] for line in lines)).strip("\n")


def licences_in(text):
    t = flat(text)
    found = {name for name, mark in MARKS.items() if re.search(mark, t)}
    if "BSD-3-Clause" in found:
        found.discard("BSD-2-Clause")
    return found


def choices(expr):
    """An SPDX expression as a list of groups: one licence of each group is needed."""
    expr = re.sub(r"\s*/\s*", " OR ", expr)
    groups = []
    for part in re.split(r"\s+AND\s+", expr):
        groups.append([p.strip() for p in part.strip(" ()").split(" OR ")])
    if any("AND" in p or "(" in p for g in groups for p in g):
        die(f"can't read the licence expression {expr!r}")
    return groups


class Texts:
    """Every licence text once, numbered in the order it is first needed."""

    def __init__(self):
        self.items, self.index = [], {}

    def add(self, text, user):
        text = tidy(text)
        key = flat(text)
        if key not in self.index:
            self.index[key] = len(self.items)
            self.items.append((text, []))
        n = self.index[key]
        if user not in self.items[n][1]:
            self.items[n][1].append(user)
        return n + 1


def crates():
    """Every crate linked into the program: normal dependencies for Linux x86_64 with the
    features Housekeeper uses. Build scripts, procedural macros and test tools are not linked."""
    tree = run("cargo", "tree", "--locked", "--target", TARGET, "-e", "normal,no-proc-macro", "--prefix", "none", "--no-dedupe", "-f", "{p}|{l}")
    wanted = {}
    for line in tree.splitlines():
        if line.strip():
            pkg, licence = line.replace(" (*)", "").split("|")
            name, version = pkg.split()[:2]
            wanted[(name, version[1:])] = licence
    meta = json.loads(run("cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", TARGET))
    found = {(p["name"], p["version"]): p for p in meta["packages"]}
    out = []
    for (name, version), licence in sorted(wanted.items(), key=lambda x: (x[0][0].lower(), x[0][1])):
        p = found[(name, version)]
        if name == "housekeeper":
            continue
        if not (p["source"] or "").startswith("registry+https://github.com/rust-lang/crates.io-index"):
            die(f"{name} {version} doesn't come from crates.io: add where its source is")
        if not licence:
            die(f"{name} {version} states no licence")
        out.append((name, version, licence, Path(p["manifest_path"]).parent))
    return out


def files_of(name, folder):
    skip = SKIP_DIRS | SKIP_IN_CRATE.get(name, set())
    for base, dirs, files in os.walk(folder):
        dirs[:] = sorted(d for d in dirs if d not in skip)
        for f in sorted(files):
            yield Path(base) / f


def comments(path):
    """The comment blocks of a source file that hold a copyright line, without comment marks."""
    text = read(path)
    if not COPYRIGHT.search(text):
        return
    if path.suffix == ".xml":
        blocks = re.findall(r"<copyright>(.*?)</copyright>", text, re.S)
        blocks = [html.unescape(re.sub(r"<!\[CDATA\[|\]\]>", "", b)) for b in blocks]
    else:
        blocks = [re.sub(r"(?m)^[ \t]*\*+(?=[ \t]|$)", "", b) for b in re.findall(r"/\*+!?(.*?)\*+/", text, re.S)]
        rest = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
        for run_ in re.findall(r"(?m)(?:^[ \t]*(?://|#(?!\[|!\[)|;|%)[^\n]*\n?)+", rest):
            blocks.append(re.sub(r"(?m)^[ \t]*(//+!?|#+!?|;+|%+)", "", run_))
    for b in blocks:
        if COPYRIGHT.search(b):
            yield tidy(re.sub(r"(?m)^[ \t]*[=*-]{5,}[ \t]*$", "", b))


def credit(name, version, licence, folder, texts):
    """One crate: the licence used, its texts, and other people's notices in its source."""
    label = f"{name} {version}"
    own = [f for f in files_of(name, folder) if LICENCE_FILE.match(f.name) and f.suffix not in {".rs", ".svg", ".html"}]
    saved = UPSTREAM / f"{name}-{version}"
    if saved.is_dir():
        own += sorted(f for f in saved.iterdir() if f.name != "SOURCE" and not f.name.startswith("AUTHORS"))
    bodies = [(f, read(f)) for f in own]
    if f"{name}-{version}" in STANDARD_TEXT:
        bodies.append((Path("(standard text)"), standard(STANDARD_TEXT[f"{name}-{version}"])))
    kinds = {f: licences_in(t) for f, t in bodies}
    have = set().union(*kinds.values()) if kinds else set()

    chosen = []
    for group in choices(licence):
        pick = next((p for p in PREFER if p in group and p in have), None) or next((g for g in group if g in ACCEPT and g in have), None)
        if not pick:
            die(f"{label} ({licence}): no text found for any of {group}; files: {[f.name for f in own]}")
        chosen.append(pick)

    # The texts of the licences used. A text of a licence not used is left out only when it is
    # one side of the crate's own choice; notices for borrowed code always stay.
    offered = {o for g in choices(licence) for o in g}
    numbers, kept = [], ""
    for f, text in bodies:
        spare = kinds[f] and kinds[f] <= (offered | {"BSD-2-Clause"}) - set(chosen) and f.parent in (folder, saved)
        if not spare and text.strip():
            numbers.append(texts.add(text, label))
            kept += " " + flat(text)
    authors = [f for d in (folder, saved) if d.is_dir() for f in d.iterdir() if f.name.startswith("AUTHORS")]
    if authors:
        numbers.append(texts.add(read(authors[0]), label))

    lines = {}
    for f in files_of(name, folder):
        if f.suffix.lower() not in SOURCE_FILES or LICENCE_FILE.match(f.name):
            continue
        for block in comments(f):
            rows = block.split("\n")
            held = [r.strip() for r in rows if COPYRIGHT.search(r)]
            for r in held:
                r = re.sub(r"\s+", " ", r).strip(" .-")
                if len(r) < 200 and flat(r) not in kept:
                    lines[r] = True
            if not GRANT.search(block) or flat(block) in kept:
                continue
            # Copyright lines on top, then the terms: many files share the same terms.
            last = max(i for i, r in enumerate(rows) if COPYRIGHT.search(r))
            terms = "\n".join(rows[last + 1:])
            top = all(not r.strip() or COPYRIGHT.search(r) for r in rows[:last + 1])
            body = terms if top and GRANT.search(terms) else block
            if flat(body) not in kept:
                numbers.append(texts.add(body, label))
    return " and ".join(dict.fromkeys(chosen)), sorted(set(numbers)), list(lines)


def standard(name):
    path = Path(run("rustc", "--print", "sysroot").strip()) / f"share/doc/rust/licenses/{name}.txt"
    if not path.is_file():
        die(f"{path} is missing; install Rust with rustup's rust-docs or use the official build")
    return read(path)


def rust_library(texts, linked):
    """Rust's standard library, from the notices that come with the compiler."""
    sysroot = Path(run("rustc", "--print", "sysroot").strip())
    page = read(sysroot / "share/doc/rust/COPYRIGHT-library.html")
    parts = re.split(r"(?=<h3>)", page)
    sections = {re.search(r"📦 (\S+)</h3>", p).group(1): p for p in parts[1:]}
    libs = {re.match(r"lib(.+)-[0-9a-f]{16}\.rlib$", f.name) for f in (sysroot / f"lib/rustlib/{TARGET}/lib").iterdir()}
    names = {m.group(1).replace("_", "-") for m in libs if m}
    # Rust's own parts, and those only used by tests and macros.
    names -= {n.replace("_", "-") for n in ("alloc", "core", "std", "std_detect", "sysroot", "unwind", "panic_abort", "panic_unwind", "compiler_builtins",
              "rustc_std_workspace_alloc", "rustc_std_workspace_core", "rustc_std_workspace_std", "proc_macro", "test", "getopts", "profiler_builtins")}
    out = []
    # `compiler_builtins` holds the maths functions of the libm crate.
    for want in sorted(names | {"libm"}):
        hits = sorted(k for k in sections if re.match(re.escape(want) + r"-\d", k.replace("_", "-")))
        numbers, stated = [], ""
        for hit in hits:
            stated = html.unescape(re.search(r"<b>License:</b> (.*?)</p>", sections[hit]).group(1))
            for title, text in re.findall(r"<summary><code>(.*?)</code></summary>\s*<pre>(.*?)</pre>", sections[hit], re.S):
                text = html.unescape(text)
                if want != "libm" and licences_in(text) and "MIT" not in licences_in(text) and "MIT" in stated:
                    continue
                numbers.append(texts.add(text, f"Rust library: {want}"))
        if not hits:
            # Left out of Rust's page: the same crate is also one of ours.
            mine = [c for c in linked if c[0].replace("_", "-") == want]
            if not mine:
                die(f"no licence found for {want}, part of Rust's standard library")
            stated = mine[0][2]
            text = next(read(f) for f in mine[0][3].iterdir() if LICENCE_FILE.match(f.name) and "MIT" in licences_in(read(f)))
            numbers.append(texts.add(text, f"Rust library: {want}"))
        if not numbers:
            die(f"no licence text for {want}, part of Rust's standard library")
        out.append(f"  {want}: {stated}; text {refs(numbers)}")
    intree = page[page.index('<h2 id="in-tree-files">'):page.index('<h2 id="out-of-tree-dependencies">')]
    holders = list(dict.fromkeys(html.unescape(h) for h in re.findall(r"<b>Copyright:</b> (.*?)</p>", intree)))
    mit = "\n".join(f"Copyright {h}" for h in holders) + "\n\n" + standard("MIT").split("<copyright holders>", 1)[1].strip()
    # Rust offers MIT or Apache-2.0; parts of compiler_builtins need Apache-2.0 with LLVM's exception.
    own = [texts.add(t, "Rust library") for t in (mit, standard("Apache-2.0"), standard("LLVM-exception"), standard("Unicode-3.0"))]
    version = run("rustc", "--version").strip()
    return version, own, out


def refs(numbers):
    return ", ".join(f"[{n}]" for n in sorted(set(numbers)))


def rule(title):
    return f"\n\n{'=' * 78}\n{title}\n{'=' * 78}\n"


def build():
    texts, linked = Texts(), crates()
    by_name = {c[0]: c for c in linked}
    entries, chosen_count = [], {}
    for name, version, licence, folder in linked:
        used, numbers, lines = credit(name, version, licence, folder, texts)
        chosen_count[used] = chosen_count.get(used, 0) + 1
        entry = f"{name} {version}\n  Stated licence: {licence}\n"
        if len(choices(licence)[0]) > 1 or len(choices(licence)) > 1:
            entry += f"  Used under: {used}\n"
        entry += f"  Source: https://crates.io/crates/{name}/{version}\n  Texts: {refs(numbers)}\n"
        saved = UPSTREAM / f"{name}-{version}/SOURCE"
        if saved.is_file():
            rows = read(saved).splitlines()
            notes = [r[1:].strip() for r in rows if r.startswith("#")] or ["The crate ships no licence file."]
            entry += "".join(f"  {n}\n" for n in notes) + "  Texts taken from:\n" + "".join(f"    {r}\n" for r in rows if r and not r.startswith("#"))
        if f"{name}-{version}" in STANDARD_TEXT:
            entry += "  Neither the crate nor its repository has a licence file, so this is the standard text.\n"
        if lines:
            entry += "  Copyright lines in its source:\n" + "".join(f"    {line}\n" for line in lines)
        entries.append(entry)

    version, rust_own, rust_parts = rust_library(texts, linked)

    # Things a crate carries that aren't its own.
    def extra(folder, user):
        return [texts.add(read(f), user) for f in sorted((UPSTREAM / folder).iterdir()) if f.name in ("LICENSE-MIT", "NOTICE") or (f.name == "LICENSE" and folder != "slug")]

    terminal, slug = extra("microsoft-terminal", "Shader code: Windows Terminal"), extra("slug", "Shader code: Slug")
    borrowed = "".join(
        f"  {crate}: {what}\n    {who}: {licence}, text {refs(extra(folder, 'Borrowed code: ' + folder))}\n"
        for crate, what, who, licence, folder in BORROWED)
    freetype = refs(extra("freetype", "Borrowed code: freetype"))
    lucide = texts.add(read(by_name["gpui-kit-assets"][3] / "LICENSE-LUCIDE"), "Lucide icons")

    # Licences with conditions beyond "keep this notice". Both must be looked at again if they change.
    copyleft = [c for c in linked if any(p.startswith(("MPL", "GPL", "LGPL", "AGPL", "EPL", "CDDL", "EUPL")) for g in choices(c[2]) if len(g) == 1 for p in g)]
    if [c[0] for c in copyleft] != ["option-ext"]:
        die(f"new copyleft crates to describe: {copyleft}")
    ext = by_name["option-ext"]
    plasma = by_name["wayland-protocols-plasma"]
    blur = read(plasma[3] / "plasma-wayland-protocols/src/protocols/blur.xml")
    if "LGPL-2.1-or-later" not in blur:
        die("blur.xml is no longer LGPL-2.1-or-later: update the text about it")
    lgpl = texts.add(read(plasma[3] / "plasma-wayland-protocols/COPYING.LIB"), "KDE blur protocol")
    sha = json.loads(read(ext[3] / ".cargo_vcs_info.json"))["git"]["sha1"]

    for crate, *_ in BORROWED:
        if crate not in by_name:
            die(f"{crate} is no longer in the program: take it out of BORROWED")
    by_version = re.search(r'(?m)^version = "(.+)"', read(ROOT / "Cargo.toml")).group(1)

    out = f"""Third-party licences for Housekeeper
====================================

Housekeeper itself is under the MIT License; see LICENSE. The Linux x86_64 program
also contains the work of others, listed here with their copyright notices and terms.

  1. Parts with extra terms
  2. Icons, borrowed code, shaders, C code and Rust's standard library
  3. Rust crates ({len(linked)})
  4. Licence texts ({len(texts.items)}), numbered [1], [2] and so on

Made by licenses/generate.py from Cargo.lock and {version}. Don't edit it by hand.
"""
    out += rule("1. Parts with extra terms")
    out += f"""
option-ext {ext[1]}: Mozilla Public License 2.0, text {refs([n + 1 for n, (t, _) in enumerate(texts.items) if "MPL-2.0" in licences_in(t)])}
  Used unchanged. Its source code is available under that licence at:
    https://static.crates.io/crates/option-ext/option-ext-{ext[1]}.crate
    https://github.com/soc/option-ext/tree/{sha}

KDE blur protocol: GNU Lesser General Public License 2.1 or later, text [{lgpl}]
  The crate wayland-protocols-plasma {plasma[1]} is MIT, but it makes Rust code from KDE's
  protocol descriptions. The program contains the code made from one of them, blur.xml,
  which is used unchanged. That code and its use are covered by the LGPL. Its source
  code is below, and in:
    https://static.crates.io/crates/wayland-protocols-plasma/wayland-protocols-plasma-{plasma[1]}.crate
  Housekeeper's own source code is public, so you can change this part and build the
  program again: https://github.com/mohammad-malik/housekeeper/tree/v{by_version}

{indent(tidy(blur), "    ")}

FreeType code in the skrifa and read-fonts crates: FreeType License, text {freetype}
  Portions of this software are copyright © 1996-2023 The FreeType Project
  (https://freetype.org). All rights reserved. This software is based in part on the
  work of the FreeType Team. Their code is a changed version, rewritten in Rust.
  The CFF font code comes from Adobe's part of FreeType: Copyright 2007-2014 Adobe
  Systems Incorporated.

JPEG code in the image crate
  This software is based in part on the work of the Independent JPEG Group.
"""
    out += rule("2. Icons, borrowed code, shaders, C code and Rust's standard library")
    out += f"""
Lucide icons, some from Feather: ISC and MIT, text [{lucide}]
  The window's icons, from the crate gpui-kit-assets {by_name["gpui-kit-assets"][1]}. The few icons that aren't
  Lucide's belong to that crate. The GitHub mark is a trademark of GitHub.

Code and data that crates took from other projects
{borrowed}  Where such code carries its own notice, it is with the crate in part 3.

Shaders
  In the crates gpui-pre-wgpu, wgpu, wgpu-core and naga, under those crates' licences.
  Those of gpui-pre-wgpu contain code from:
    Windows Terminal, Copyright (c) Microsoft Corporation: MIT, text {refs(terminal)}
    Slug, Copyright (c) 2017 Eric Lengyel: MIT, text {refs(slug)}

C and assembly code
  ring {by_name["ring"][1]}: cryptography from BoringSSL, OpenSSL, CRYPTOGAMS and Fiat; see ring in part 3.
  wayland-backend {by_name["wayland-backend"][1]}: a small logging helper, under that crate's licence.

Fonts
  None are in the program. It uses the fonts on your computer.

Rust's standard library, {version}
  Apache-2.0 or MIT, with some parts under other terms; texts {refs(rust_own)}
  It contains these crates:
""" + "".join("  " + line + "\n" for line in rust_parts)
    out += rule(f"3. Rust crates ({len(linked)})")
    out += "\n" + "\n".join(entries)
    out += rule(f"4. Licence texts ({len(texts.items)})")
    for n, (text, users) in enumerate(texts.items, 1):
        out += f"\n{'-' * 78}\n[{n}] Used by: {wrap(', '.join(users))}\n{'-' * 78}\n\n{text}\n"
    return out, len(linked), len(texts.items), chosen_count


def indent(text, pad):
    return "\n".join((pad + line).rstrip() for line in text.split("\n"))


def wrap(text, width=76):
    lines, cur = [], ""
    for word in text.split(", "):
        if cur and len(cur) + len(word) > width:
            lines.append(cur)
            cur = ""
        cur += word + ", "
    return "\n  ".join(line.rstrip() for line in lines + [cur.rstrip(", ")])


if __name__ == "__main__":
    result, crate_count, text_count, used = build()
    if "--check" in sys.argv[1:]:
        if not OUT.is_file() or OUT.read_text(encoding="utf-8") != result:
            die(f"{OUT.name} is out of date: run python3 licenses/generate.py")
        print(f"{OUT.name} is up to date ({crate_count} crates)")
    else:
        OUT.write_text(result, encoding="utf-8")
        print(f"Wrote {OUT.name}: {crate_count} crates, {text_count} texts, {len(result) // 1024} KB")
        for k, v in sorted(used.items(), key=lambda x: -x[1]):
            print(f"  {v:4} {k}")
