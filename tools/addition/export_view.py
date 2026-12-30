"""Write the list of the chosen 117 neurons, and their held-out result, for `phineas view`.

    python3 tools/addition/export_view.py

Reads results/addition/{map,held-out}.json and results/raw/addition/map.safetensors, and
writes crates/phineas-view/src/chosen_117.json. It needs only Python's standard library. It
copies saved numbers and stops if the list is not the one that the experiment tested.
"""

import hashlib
import json
import struct
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SETTING = {"method": "predicted-damage", "neurons": 117}
TASKS = [
    ("sums", "Two-digit sums"),
    ("subtraction", "Two-digit subtraction"),
    ("copying", "Copying a number"),
    ("language", "Simple language questions"),
]


def read_array(path, name):
    """One f64 array of a safetensors file, and its shape."""
    data = path.read_bytes()
    size = struct.unpack("<Q", data[:8])[0]
    entry = json.loads(data[8 : 8 + size])[name]
    assert entry["dtype"] == "F64"
    start, end = (8 + size + at for at in entry["data_offsets"])
    return struct.unpack(f"<{(end - start) // 8}d", data[start:end]), entry["shape"]


def chosen_neurons(neuron_map):
    """The highest scores, equal ones by lower index, as phineas-core picks them."""
    path = ROOT / "results/raw/addition/map.safetensors"
    assert hashlib.sha256(path.read_bytes()).hexdigest() == neuron_map["arrays_sha256"]
    scores, (_, per_layer) = read_array(path, "predicted_damage")
    order = sorted(range(len(scores)), key=lambda i: (-scores[i], i))
    chosen = sorted(order[: SETTING["neurons"]])
    fingerprint = hashlib.sha256(",".join(map(str, chosen)).encode()).hexdigest()
    recorded = next(s for s in neuron_map["sets"] if s["setting"] == SETTING)
    assert fingerprint == recorded["neurons_sha256"], "not the neurons that were tested"
    return [[i // per_layer, i % per_layer] for i in chosen], fingerprint


def held_out(result):
    main = result["mean_ablation"]
    other = result["secondary"]["other_group"]["tasks"]
    rows = []
    for task, name in TASKS:
        numbers = main["tasks"][task]
        before = numbers["baseline_accuracy"]
        random = [
            before * (1 - drop)
            for kind in ("layer_matched", "size_matched")
            for drop in numbers["relative_drop"][kind]["values"]
        ]
        rows.append(
            {
                "task": task,
                "name": name,
                "before": before,
                "chosen_off": numbers["accuracy"],
                "other_group_off": other[task]["accuracy"],
                "random_mean": sum(random) / len(random),
                "random_lowest": min(random),
            }
        )
    return {
        "random_groups": 2 * main["draws_of_each_kind"],
        "sums_net_drop": main["tasks"]["sums"]["net_drop"],
        "tasks": rows,
    }


def main():
    neuron_map = json.loads((ROOT / "results/addition/map.json").read_text(encoding="utf-8"))
    result = json.loads((ROOT / "results/addition/held-out.json").read_text(encoding="utf-8"))
    assert result["mean_ablation"]["setting"] == SETTING
    neurons, fingerprint = chosen_neurons(neuron_map)
    header = result["header"]
    out = {
        "model": header["model"],
        "revision": header["revision"],
        "weights_sha256": header["weights_sha256"],
        "neurons_sha256": fingerprint,
        "source": "results/addition/held-out.json",
        "held_out": held_out(result),
        "neurons": neurons,
    }
    path = ROOT / "crates/phineas-view/src/chosen_117.json"
    text = json.dumps(out, indent=2)
    # One neuron on each line, not one number.
    text = text[: text.index('"neurons": [')] + '"neurons": [\n    '
    text += ",\n    ".join(json.dumps(n) for n in neurons) + "\n  ]\n}\n"
    assert json.loads(text) == out
    path.write_text(text, encoding="utf-8")
    print(f"wrote {path.relative_to(ROOT)}: {len(neurons)} neurons")


if __name__ == "__main__":
    main()
