"""Server-side request timings from a metrics scrape (docs/admin/LOADTEST.md).

    python3 deploy/loadtest/server-timings.py OUT_DIR/server-metrics.txt [TOP]

Reads bigit_http_request_duration_seconds and prints, per method and route template, the
request count, mean and estimated 95th percentile (linear interpolation inside the bucket),
slowest first. The numbers cover everything the server answered since it started.
"""

import re
import sys
from collections import defaultdict

LINE = re.compile(r'^bigit_http_request_duration_seconds_(bucket|sum|count)\{(.*)\} (\S+)$')
LABEL = re.compile(r'(\w+)="((?:[^"\\]|\\.)*)"')


def main() -> None:
    path = sys.argv[1]
    top = int(sys.argv[2]) if len(sys.argv) > 2 else 20
    buckets = defaultdict(dict)
    sums = defaultdict(float)
    counts = defaultdict(float)
    with open(path, encoding="utf-8") as f:
        for line in f:
            m = LINE.match(line.strip())
            if not m:
                continue
            kind, labels, value = m.group(1), dict(LABEL.findall(m.group(2))), float(m.group(3))
            key = (labels["method"], labels["route"])
            if kind == "bucket":
                le = labels["le"]
                bound = float("inf") if le == "+Inf" else float(le)
                buckets[key][bound] = buckets[key].get(bound, 0) + value
            elif kind == "sum":
                sums[key] += value
            else:
                counts[key] += value
    rows = []
    for key, total in counts.items():
        if total <= 0:
            continue
        rows.append((p95(buckets[key], total), sums[key] / total, total, key))
    rows.sort(reverse=True)
    print(f"{'p95 ms':>9} {'mean ms':>9} {'count':>8}  route")
    for q, mean, total, (method, route) in rows[:top]:
        print(f"{q * 1000:9.1f} {mean * 1000:9.1f} {int(total):8d}  {method} {route}")


def p95(cumulative: dict, total: float) -> float:
    target = 0.95 * total
    lower_bound, lower_count = 0.0, 0.0
    for bound in sorted(cumulative):
        count = cumulative[bound]
        if count >= target:
            if bound == float("inf"):
                return lower_bound
            span = count - lower_count
            fraction = (target - lower_count) / span if span else 1.0
            return lower_bound + (bound - lower_bound) * fraction
        lower_bound, lower_count = bound, count
    return lower_bound


if __name__ == "__main__":
    main()
