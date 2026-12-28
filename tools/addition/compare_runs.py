"""Check that two raw results files hold the same results, apart from the time taken.

    python3 tools/addition/compare_runs.py <one results.jsonl> <another results.jsonl>
    python3 tools/addition/compare_runs.py --identical <one> <another>

Every correct mark, log-probability, loss and hash must be exactly equal. Conditions and
tasks that are in only one file are counted, not compared. With `--identical` there may be
none, and both files must have the same header and the same order. Prints no score.
"""

import json
import sys


def read(path):
    lines = open(path, encoding="utf-8").read().splitlines()
    outcomes = [json.loads(line) for line in lines[1:]]
    named = {json.dumps(o["condition"], sort_keys=True): o for o in outcomes}
    assert len(named) == len(outcomes), f"{path}: a condition was run twice"
    return json.loads(lines[0]), named


def main():
    paths = [arg for arg in sys.argv[1:] if arg != "--identical"]
    (header_a, a), (header_b, b) = map(read, paths)
    shared = [name for name in a if name in b]
    different, tasks_in_one = [], 0
    for name in shared:
        # The validation run has fewer tasks and does not describe the sets as fully.
        tasks_in_one += len(a[name]["tasks"].keys() ^ b[name]["tasks"].keys())
        both = [k for k in a[name] if k in b[name] and k not in ("seconds", "tasks")]
        tasks = [t for t in a[name]["tasks"] if t in b[name]["tasks"]]
        same = all(a[name][k] == b[name][k] for k in both)
        if not same or any(a[name]["tasks"][t] != b[name]["tasks"][t] for t in tasks):
            different.append(name)
    same_program = header_a["program_sha256"] == header_b["program_sha256"]
    same_order = list(a) == list(b)
    print(f"same program: {same_program}, same header: {header_a == header_b}")
    print(f"same conditions in the same order: {same_order}")
    print(f"tasks in only one file: {tasks_in_one}")
    print(f"{len(a)} and {len(b)} conditions, {len(shared)} in both, {len(different)} differ")
    failed = bool(different) or not shared
    if "--identical" in sys.argv:
        # A field that only one file has would not have been compared.
        fields = all(a[name].keys() == b[name].keys() for name in shared)
        same = header_a == header_b and same_order and not tasks_in_one and fields
        failed = failed or not same
        print("NOT identical" if failed else "identical")
    sys.exit(failed)


if __name__ == "__main__":
    main()
