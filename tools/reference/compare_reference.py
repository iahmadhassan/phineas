"""Measure how much Hugging Face differs from itself, and how position 0 behaves.

Reads the output of make_reference.py and writes a small JSON summary. The
tolerance in docs/METHODS.md is based on these numbers.
"""

import argparse
import itertools
import json
import statistics
from pathlib import Path

import torch
from safetensors.torch import load_file

ROOT = Path(__file__).resolve().parent.parent.parent
PAIRS = [("eager-f32", "sdpa-f32"), ("eager-f32", "sdpa-f64"), ("sdpa-f32", "sdpa-f64")]

# A limit is this many times the larger of the two f32-vs-f64 differences. Two
# correct f32 programs can each be that far from f64 in opposite directions,
# which gives 2. The other 2 allows for arithmetic done in a different order.
LIMIT_FACTOR = 4


class Difference:
    """Largest and mean absolute difference, accumulated over prompts."""

    def __init__(self):
        self.max, self.where, self.total, self.count = -1.0, None, 0.0, 0

    def add(self, a, b, prompt):
        diff = (a.double() - b.double()).abs()
        self.total += diff.sum().item()
        self.count += diff.numel()
        largest = diff.max().item()
        if largest > self.max:
            position, index = divmod(diff.argmax().item(), diff.shape[-1])
            self.max = largest
            self.where = {
                "prompt": prompt,
                "position": position,
                "index": index,
                "value": a[position, index].item(),
            }

    def result(self):
        return {"max": self.max, "mean": self.total / self.count, "max_at": self.where}


def differences(runs, prompts, layers):
    out = {}
    for left, right in PAIRS:
        logits = Difference()
        every = [Difference() for _ in range(layers)]
        later = [Difference() for _ in range(layers)]
        for p in prompts:
            a, b = runs[left][p], runs[right][p]
            logits.add(a["logits"], b["logits"], p)
            for layer in range(layers):
                x, y = a["activations"][layer], b["activations"][layer]
                every[layer].add(x, y, p)
                if len(x) > 1:
                    later[layer].add(x[1:], y[1:], p)
        out[f"{left} vs {right}"] = {
            "logits": logits.result(),
            "layers": [d.result() for d in every],
            "layers_without_position_0": [
                {"max": d.max, "mean": d.total / d.count} for d in later
            ],
        }
    return out


def limits(diffs):
    """Largest allowed difference between another f32 program and eager-f32."""
    f32_runs = [diffs["eager-f32 vs sdpa-f64"], diffs["sdpa-f32 vs sdpa-f64"]]

    def limit(pick):
        return {k: LIMIT_FACTOR * max(pick(run)[k] for run in f32_runs) for k in ("max", "mean")}

    layers = range(len(f32_runs[0]["layers"]))
    return {
        "factor": LIMIT_FACTOR,
        "logits": limit(lambda run: run["logits"]),
        "layers": [limit(lambda run, i=i: run["layers"][i]) for i in layers],
        "layers_without_position_0": [
            limit(lambda run, i=i: run["layers_without_position_0"][i]) for i in layers
        ],
    }


def size(x):
    x = x.double()
    return {
        "mean_abs": x.abs().mean().item(),
        "rms": x.pow(2).mean().sqrt().item(),
        "max_abs": x.abs().max().item(),
    }


def mean_cosine(vectors):
    unit = torch.nn.functional.normalize(torch.stack(vectors).double(), dim=-1)
    pairs = list(itertools.combinations(range(len(vectors)), 2))
    return sum((unit[i] @ unit[j]).item() for i, j in pairs) / len(pairs)


def positions(run, prompts, layers):
    """Activation sizes by position, and how far position 0 pulls the token mean."""
    multi = [p for p in prompts if len(run[p]["input_ids"]) > 1]
    out = []
    for layer in range(layers):
        acts = [run[p]["activations"][layer] for p in multi]
        distortion = []
        for a in acts:
            without = a[1:].double().mean(0)
            distortion.append(((a.double().mean(0) - without).norm() / without.norm()).item())
        by_position = {
            str(i): size(torch.stack([a[i] for a in acts if len(a) > i])) for i in range(4)
        }
        by_position["4+"] = size(torch.cat([a[4:] for a in acts]))
        first = torch.stack([a[0] for a in acts])
        largest = first.abs().mean(0).argmax().item()
        out.append(
            {
                "all_positions": size(torch.cat(acts)),
                "position_0": by_position["0"],
                "later_positions": size(torch.cat([a[1:] for a in acts])),
                "by_position": by_position,
                "largest_neuron_at_position_0": {
                    "index": largest,
                    "min": first[:, largest].min().item(),
                    "max": first[:, largest].max().item(),
                },
                "neurons_over_100_at_position_0": (first.abs() > 100).any(0).sum().item(),
                # How alike two different prompts look at the same place.
                "cosine_between_prompts_position_0": mean_cosine([a[0] for a in acts]),
                "cosine_between_prompts_last_token": mean_cosine([a[-1] for a in acts]),
                # |mean over all tokens - mean without position 0| / |mean without position 0|
                "mean_shift_from_position_0": {
                    "median": statistics.median(distortion),
                    "max": max(distortion),
                },
            }
        )
    return {"prompts": multi, "layers": out}


def top_tokens(runs, prompts):
    """Top-token agreement, and the gap between the top two reference logits."""
    margins, total = [], 0
    disagreements = {f"{a} vs {b}": [] for a, b in PAIRS}
    for p in prompts:
        reference = runs["eager-f32"][p]["logits"].double()
        top = reference.topk(2).values
        gap = top[:, 0] - top[:, 1]
        total += len(gap)
        margins += [
            {"prompt": p, "position": i, "margin": g} for i, g in enumerate(gap.tolist())
        ]
        for a, b in PAIRS:
            differ = runs[a][p]["logits"].argmax(-1) != runs[b][p]["logits"].argmax(-1)
            for i in differ.nonzero()[:, 0].tolist():
                disagreements[f"{a} vs {b}"].append(
                    {"prompt": p, "position": i, "margin": gap[i].item()}
                )
    margins.sort(key=lambda m: m["margin"])
    return {
        "positions": total,
        "disagreements": disagreements,
        "smallest_margins": margins[:10],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--raw", type=Path, default=ROOT / "results/raw/reference")
    parser.add_argument(
        "--out", type=Path, default=ROOT / "results/reference/qwen2.5-0.5b.json"
    )
    args = parser.parse_args()

    metadata = json.loads((args.raw / "metadata.json").read_text(encoding="utf-8"))
    prompts = [p["id"] for p in metadata["prompts"]]
    names = sorted({name for pair in PAIRS for name in pair})
    runs = {n: {p: load_file(args.raw / n / f"{p}.safetensors") for p in prompts} for n in names}
    for p in prompts:
        ids = runs["eager-f32"][p]["input_ids"]
        assert all(torch.equal(ids, runs[n][p]["input_ids"]) for n in names)
    layers = runs["eager-f32"][prompts[0]]["activations"].shape[0]
    logits = torch.cat([runs["eager-f32"][p]["logits"] for p in prompts])

    diffs = differences(runs, prompts, layers)
    summary = {
        "metadata": metadata,
        "differences": diffs,
        "proposed_limits": limits(diffs),
        "logit_size": size(logits),
        "top_token": top_tokens(runs, prompts),
        "position_0": positions(runs["eager-f32"], prompts, layers),
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(summary, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"wrote {args.out}")


if __name__ == "__main__":
    main()
