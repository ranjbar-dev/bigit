"""A `git fast-import` stream for the load test's long-history repository (seed.sh).

    python3 deploy/loadtest/history.py COMMITS | git fast-import

The first commit adds 2,000 files spread over a tree 10 directories deep; every later
commit changes one to three of them, so the history has COMMITS commits on `main` and the
tree keeps a realistic shape. Deterministic, so runs are comparable.
"""

import random
import sys

FILES = 2000
DEPTH = 10


def path(i: int) -> str:
    parts = [f"mod{(i >> (2 * level)) % 4}" for level in range(1 + i % DEPTH)]
    return "/".join(["src", *parts, f"file{i}.rs"])


def blob(text: str) -> bytes:
    data = text.encode()
    return b"data %d\n%s\n" % (len(data), data)


def main() -> None:
    commits = int(sys.argv[1])
    rng = random.Random(42)
    out = sys.stdout.buffer
    paths = [path(i) for i in range(FILES)]
    when = 1_700_000_000
    for n in range(1, commits + 1):
        when += 600
        out.write(b"commit refs/heads/main\n")
        out.write(b"committer Load Test <load@example.test> %d +0000\n" % when)
        out.write(blob(f"change {n}\n\nGenerated history for the load test."))
        changed = range(FILES) if n == 1 else rng.sample(range(FILES), rng.randint(1, 3))
        for i in changed:
            body = f"// {paths[i]}\npub fn f{i}() -> u64 {{\n    {n * 31 + i}\n}}\n"
            out.write(b"M 100644 inline %s\n" % paths[i].encode())
            out.write(blob(body))
        out.write(b"\n")
    out.write(b"done\n")


if __name__ == "__main__":
    main()
