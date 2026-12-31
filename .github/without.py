"""Each behaviour taken out in turn: its test passes with it and fails, not failing to compile, without it."""
import os
import pathlib
import re
import subprocess
import sys

import json
OUT = [tuple(one) for one in json.loads(pathlib.Path(__file__).with_name('without.json').read_text())]
HALF = int(sys.argv[1])
OUT = OUT[HALF::2]


def ran(crate, test):
    more = ["--features", "lemonfiber-manifest/testing"] if crate == "lemonfiber-bundled" else []
    done = subprocess.run(
        ["cargo", "nextest", "run", "--color", "never", "-p", crate, *more, "-E", f"test({test})", "--no-fail-fast"],
        capture_output=True, text=True, check=False, env={**os.environ, "CARGO_TERM_COLOR": "never"})
    said = done.stdout + done.stderr
    return done.returncode, re.search(r"Summary \[.*\] +[1-9]\d* tests? run", said) is not None, said


wrong = []
for path, held, gone, crate, test in OUT:
    at = pathlib.Path(path)
    whole = at.read_text()
    name = f"{crate} {test} without {held.strip()[:60]!r}"
    if held not in whole:
        wrong.append(f"{name}: not in {path}")
        continue
    code, tested, said = ran(crate, test)
    if code or not tested:
        wrong.append(f"{name}: does not pass as it is\n{said[-2500:]}")
        continue
    at.write_text(whole.replace(held, gone, 1))
    code, tested, said = ran(crate, test)
    at.write_text(whole)
    red = code != 0 and tested
    print(("RED WITHOUT IT  " if red else "NOT RED         ") + name, flush=True)
    if not red:
        wrong.append(f"{name}\n{said[-2500:]}")
print("\n".join(wrong))
sys.exit(bool(wrong))
