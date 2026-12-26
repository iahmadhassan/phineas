"""Check that the proposed limits accept correct programs and reject wrong ones.

Every case runs Hugging Face's eager f32 model and is compared with the saved
eager-f32 reference. The "correct" cases only change the order of arithmetic.
The "wrong" cases contain a small, realistic porting mistake.
"""

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
OLD_CPU = {
    "ATEN_CPU_CAPABILITY": "default",
    "MKL_CBWR": "COMPATIBLE",
    "ONEDNN_MAX_CPU_ISA": "SSE41",
}
# name: (should pass, threads, extra environment)
CASES = {
    "correct: no AVX instructions": (True, 8, OLD_CPU),
    "correct: 1 thread": (True, 1, {}),
    "correct: 1 thread, no AVX instructions": (True, 1, OLD_CPU),
    "wrong: norm epsilon 1e-5, not 1e-6": (False, 8, {}),
    "wrong: norm epsilon 1e-5 in layer 12 only": (False, 8, {}),
    "wrong: RoPE base 10,000, not 1,000,000": (False, 8, {}),
    "wrong: RoPE base 1% too small": (False, 8, {}),
}


def alter(model, case):
    import torch

    norms = [m for m in model.modules() if type(m).__name__ == "Qwen2RMSNorm"]
    if case == "wrong: norm epsilon 1e-5, not 1e-6":
        for norm in norms:
            norm.variance_epsilon = 1e-5
    elif case == "wrong: norm epsilon 1e-5 in layer 12 only":
        model.model.layers[12].input_layernorm.variance_epsilon = 1e-5
        model.model.layers[12].post_attention_layernorm.variance_epsilon = 1e-5
    elif case.startswith("wrong: RoPE base"):
        base = 10_000.0 if "10,000" in case else 990_000.0
        rotary = model.model.rotary_emb
        dim = 2 * len(rotary.inv_freq)
        rotary.inv_freq = 1.0 / (base ** (torch.arange(0, dim, 2, dtype=torch.float) / dim))
    else:
        assert case.startswith("correct:"), case


def run_case(case, raw, limits):
    import torch
    from huggingface_hub import snapshot_download
    from safetensors.torch import load_file
    from transformers import AutoModelForCausalLM

    from compare_reference import Difference
    from make_reference import MODEL_FILES, MODEL_ID, REVISION

    torch.set_num_threads(CASES[case][1])
    model_dir = snapshot_download(
        MODEL_ID, revision=REVISION, allow_patterns=MODEL_FILES, local_files_only=True
    )
    model = AutoModelForCausalLM.from_pretrained(
        model_dir, dtype=torch.float32, attn_implementation="eager", local_files_only=True
    ).eval()
    alter(model, case)
    captured = {}
    for index, layer in enumerate(model.model.layers):
        layer.mlp.down_proj.register_forward_pre_hook(
            lambda _module, args, index=index: captured.__setitem__(index, args[0][0].clone())
        )
    count = len(model.model.layers)
    logits = Difference()
    every, later = [[Difference() for _ in range(count)] for _ in range(2)]
    top_changed = 0
    for path in sorted((raw / "eager-f32").glob("*.safetensors")):
        reference = load_file(path)
        with torch.inference_mode():
            out = model(input_ids=reference["input_ids"][None], use_cache=False).logits[0]
        logits.add(reference["logits"], out, path.stem)
        top_changed += (reference["logits"].argmax(-1) != out.argmax(-1)).sum().item()
        for i in range(count):
            a, b = reference["activations"][i], captured[i]
            every[i].add(a, b, path.stem)
            if len(a) > 1:
                later[i].add(a[1:], b[1:], path.stem)

    def share(diff, limit):
        """Fraction of the limit used; over 1 is a failure."""
        return max(diff.max / limit["max"], diff.total / diff.count / limit["mean"])

    layer_shares = [
        max(
            share(every[i], limits["layers"][i]),
            share(later[i], limits["layers_without_position_0"][i]),
        )
        for i in range(count)
    ]
    logit_share = share(logits, limits["logits"])
    return {
        "case": case,
        "passes": max(layer_shares + [logit_share]) <= 1,
        "logits": {"max": logits.max, "mean": logits.total / logits.count},
        "layers": [{"max": d.max, "mean": d.total / d.count} for d in every],
        "logits_share_of_limit": logit_share,
        "worst_layer_share_of_limit": max(layer_shares),
        "worst_layer": layer_shares.index(max(layer_shares)),
        "layers_over_limit": [i for i, s in enumerate(layer_shares) if s > 1],
        "top_token_changes": top_changed,
        "cpu_capability": torch.backends.cpu.get_cpu_capability(),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--raw", type=Path, default=ROOT / "results/raw/reference")
    parser.add_argument("--summary", type=Path, default=ROOT / "results/reference/qwen2.5-0.5b.json")
    parser.add_argument("--out", type=Path, default=ROOT / "results/reference/limit-checks.json")
    parser.add_argument("--case", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.case:
        limits = json.loads(args.summary.read_text(encoding="utf-8"))["proposed_limits"]
        print(json.dumps(run_case(args.case, args.raw, limits)))
        return

    results = []
    for case, (should_pass, threads, env) in CASES.items():
        # A new process, because these variables are read when PyTorch loads.
        done = subprocess.run(
            [sys.executable, __file__, "--case", case, "--raw", args.raw, "--summary", args.summary],
            env=os.environ | env, stdout=subprocess.PIPE, text=True, check=True,
        )
        result = json.loads(done.stdout.splitlines()[-1])
        result |= {"should_pass": should_pass, "threads": threads, "environment": env}
        results.append(result)
        print(
            f"{case:44} {'pass' if result['passes'] else 'FAIL'}"
            f"  logits {result['logits_share_of_limit']:9.2f}x"
            f"  worst layer {result['worst_layer_share_of_limit']:9.2f}x (layer {result['worst_layer']})"
            f"  layers over {len(result['layers_over_limit']):2}"
            f"  top changes {result['top_token_changes']}",
            flush=True,
        )
    args.out.write_text(json.dumps(results, indent=1) + "\n", encoding="utf-8")
    as_expected = all(r["passes"] == r["should_pass"] for r in results)
    print("limits behave as expected" if as_expected else "LIMITS DO NOT BEHAVE AS EXPECTED")
    sys.exit(not as_expected)


if __name__ == "__main__":
    main()
