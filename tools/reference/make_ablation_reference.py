"""Run the official Hugging Face Qwen2 with neurons switched off, as reference data.

The prompts are the ones the limits in docs/METHODS.md were measured on. Neurons are
overwritten at the input of `down_proj`, at every position except 0, which is what
`phineas-core` does. The saved activations are the values before a layer's own
neurons are overwritten.

Two cases are wrong on purpose. The Rust code runs them correctly, so it must NOT
match them. If it does, the check cannot see such mistakes.

Also saves the gradient of an answer's log-probability for every neuron, on questions
that are not in the addition experiment.
"""

import argparse
import gc
import json
from pathlib import Path

import torch
from huggingface_hub import snapshot_download
from safetensors.torch import load_file, save_file
from transformers import AutoModelForCausalLM, AutoTokenizer

from compare_reference import LIMIT_FACTOR, Difference
from make_reference import HERE, MODEL_FILES, MODEL_ID, REVISION, ROOT, VARIANTS
from make_reference import remove_float32_casts, sha256

SEED = 20261226
LAYERS, WIDTH = 24, 4864
OUTLIERS = [2 * WIDTH + 813, 3 * WIDTH + 2247, 21 * WIDTH + 567]
QUESTIONS = [
    ("sum", "12 + 35 = 47\n64 + 3 = 67\n", "5 + 4 = ", "9"),
    ("sum-two-digits", "12 + 35 = 47\n64 + 3 = 67\n", "8 + 7 = ", "15"),
    ("copy", "12 | 35 = 12\n64 | 3 = 64\n", "7 | 2 = ", "7"),
    ("capital", "The capital of Spain is Madrid.\nThe capital of India is New Delhi.\n",
     "The capital of Sweden is", " Stockholm"),
]


def neuron_sets():
    """Flat indices, layer * 4,864 + neuron."""
    random = torch.Generator().manual_seed(SEED)

    def draw(count, low=0, high=LAYERS * WIDTH):
        return (low + torch.randperm(high - low, generator=random)[:count]).tolist()

    small = draw(114)
    return {
        "small": sorted(set(small) | set(draw(3))),
        "large": sorted(draw(2335)),
        "one-layer": sorted(draw(584, 12 * WIDTH, 13 * WIDTH)),
        "outliers": sorted(set(draw(114)) | set(OUTLIERS)),
    }


def activation_means(raw, prompts):
    """Mean over every position except 0, over all prompts."""
    total, count = torch.zeros(LAYERS, WIDTH, dtype=torch.float64), 0
    for prompt in prompts:
        activations = load_file(raw / "eager-f32" / f"{prompt}.safetensors")["activations"]
        total += activations[:, 1:].double().sum(1)
        count += activations.shape[1] - 1
    return (total / count).float().flatten()


def make_cases(means):
    """name: (neurons and values for Rust, neurons for Hugging Face, first position)."""
    cases = {}
    for name, neurons in neuron_sets().items():
        index = torch.tensor(neurons)
        cases[f"{name}-zero"] = (index, torch.zeros(len(index)), index, 1)
        cases[f"{name}-mean"] = (index, means[index], index, 1)
    index, values, _, _ = cases["small-mean"]
    shifted = index.clone()
    present = set(index.tolist())
    at = next(i for i, n in enumerate(index.tolist()) if n + 1 not in present)
    shifted[at] += 1
    cases["wrong-one-neuron-off-by-one"] = (index, values, shifted, 1)
    cases["wrong-position-0-ablated-too"] = (index, values, index, 0)
    return cases


def load(variant, model_dir):
    attention, dtype = VARIANTS[variant]
    model = AutoModelForCausalLM.from_pretrained(
        model_dir, dtype=dtype, attn_implementation=attention, local_files_only=True
    ).eval()
    model.requires_grad_(False)
    if dtype == torch.float64:
        remove_float32_casts(model)
    return model


class Editor:
    """Hooks that record every layer's neurons and then overwrite some of them."""

    def __init__(self, model):
        self.edits, self.first, self.captured = {}, 1, {}
        for layer, block in enumerate(model.model.layers):
            block.mlp.down_proj.register_forward_pre_hook(
                lambda _module, args, layer=layer: self.hook(layer, args[0])
            )

    def set(self, neurons, values, first, dtype):
        self.edits, self.first = {}, first
        for layer in range(LAYERS):
            here = neurons // WIDTH == layer
            if here.any():
                self.edits[layer] = (neurons[here] % WIDTH, values[here].to(dtype))

    def hook(self, layer, x):
        self.captured[layer] = x[0].detach().clone()
        if layer not in self.edits:
            return None
        neurons, values = self.edits[layer]
        x = x.clone()
        x[:, self.first :, neurons] = values
        return (x,)


def run_cases(variant, model_dir, cases, prompts, raw, out):
    """Save the eager f32 run. For the f64 run, only compare it with the saved one."""
    model = load(variant, model_dir)
    dtype = VARIANTS[variant][1]
    editor = Editor(model)
    files, errors = {}, {}
    for case, (_, values, neurons, first) in cases.items():
        if dtype == torch.float64 and case.startswith("wrong"):
            continue
        editor.set(neurons, values, first, dtype)
        logit_error, layer_errors = Difference(), [Difference() for _ in range(LAYERS)]
        for prompt in prompts:
            ids = load_file(raw / "eager-f32" / f"{prompt}.safetensors")["input_ids"]
            with torch.inference_mode():
                logits = model(input_ids=ids[None], use_cache=False).logits[0]
            activations = torch.stack([editor.captured[i] for i in range(LAYERS)])
            path = out / case / f"{prompt}.safetensors"
            if dtype == torch.float32:
                path.parent.mkdir(parents=True, exist_ok=True)
                save_file(
                    {
                        "input_ids": ids.clone(),
                        "logits": logits.contiguous().clone(),
                        "activations": activations.contiguous(),
                    },
                    path,
                )
                files[f"{case}/{prompt}.safetensors"] = sha256(path)
            else:
                saved = load_file(path)
                logit_error.add(saved["logits"], logits, prompt)
                for i in range(LAYERS):
                    layer_errors[i].add(saved["activations"][i], activations[i], prompt)
        if dtype == torch.float64:
            errors[case] = {
                "logits": logit_error.result(),
                "layers": [e.result() for e in layer_errors],
            }
        print(f"  {variant:10} {case}", flush=True)
    del model, editor
    gc.collect()
    return files, errors


def run_gradients(variant, model_dir, tokenizer):
    """Gradient of the answer's log-probability for every neuron at every position."""
    model = load(variant, model_dir)
    dtype = VARIANTS[variant][1]
    shifts = {}

    def hook(layer, x):
        shifts[layer] = torch.zeros_like(x, requires_grad=True)
        return (x + shifts[layer],)

    for layer, block in enumerate(model.model.layers):
        block.mlp.down_proj.register_forward_pre_hook(
            lambda _module, args, layer=layer: hook(layer, args[0])
        )
    out = {}
    for name, examples, question, answer in QUESTIONS:
        ids = tokenizer(examples + question + answer)["input_ids"]
        count = len(tokenizer(answer)["input_ids"])
        assert ids[-count:] == tokenizer(answer)["input_ids"]
        logits = model(input_ids=torch.tensor([ids]), use_cache=False).logits[0]
        assert logits.dtype == dtype
        chosen = logits.log_softmax(-1)[-count - 1 : -1].gather(1, torch.tensor(ids[-count:])[:, None])
        chosen.sum().backward()
        out[name] = torch.stack([shifts[i].grad[0] for i in range(LAYERS)])
    del model
    gc.collect()
    return out


def gradient_limits(runs):
    """The rule in docs/METHODS.md: 4 times the f32 rounding error of Hugging Face."""
    errors = []
    for variant in ("eager-f32", "sdpa-f32"):
        error = Difference()
        for name, exact in runs["sdpa-f64"].items():
            for layer in range(LAYERS):
                error.add(runs[variant][name][layer], exact[layer], name)
        errors.append(error.result())
    return {k: LIMIT_FACTOR * max(e[k] for e in errors) for k in ("max", "mean")}


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--threads", type=int, default=8)
    parser.add_argument("--raw", type=Path, default=ROOT / "results/raw/reference")
    parser.add_argument("--out", type=Path, default=ROOT / "results/raw/reference-ablation")
    parser.add_argument("--summary", type=Path, default=ROOT / "results/reference/ablation.json")
    args = parser.parse_args()
    torch.set_num_threads(args.threads)
    model_dir = Path(
        snapshot_download(
            MODEL_ID, revision=REVISION, allow_patterns=MODEL_FILES, local_files_only=True
        )
    )
    prompts = [json.loads(line)["id"] for line in (HERE / "prompts.jsonl").open(encoding="utf-8")]
    args.out.mkdir(parents=True, exist_ok=True)

    cases = make_cases(activation_means(args.raw, prompts))
    edits = {}
    for case, (neurons, values, _, _) in cases.items():
        edits[f"{case}.neurons"] = neurons.contiguous().clone()
        edits[f"{case}.values"] = values.contiguous().clone()
    save_file(edits, args.out / "cases.safetensors")
    files, _ = run_cases("eager-f32", model_dir, cases, prompts, args.raw, args.out)
    _, errors = run_cases("sdpa-f64", model_dir, cases, prompts, args.raw, args.out)

    tokenizer = AutoTokenizer.from_pretrained(model_dir, local_files_only=True)
    runs = {variant: run_gradients(variant, model_dir, tokenizer) for variant in VARIANTS}
    save_file(
        {name: g.contiguous() for name, g in runs["eager-f32"].items()},
        args.out / "gradients.safetensors",
    )
    for name in ("cases", "gradients"):
        files[f"{name}.safetensors"] = sha256(args.out / f"{name}.safetensors")
    summary = {
        "model": MODEL_ID,
        "revision": REVISION,
        "seed": SEED,
        "cases": {
            case: {"neurons": len(neurons), "must_match": not case.startswith("wrong")}
            for case, (neurons, _, _, _) in cases.items()
        },
        "prompts": prompts,
        "information_only_hf_f32_vs_f64": errors,
        "gradients": {
            "questions": [
                dict(zip(("id", "examples", "question", "answer"), q)) for q in QUESTIONS
            ],
            "limit": gradient_limits(runs),
            "largest": max(g.abs().max().item() for g in runs["sdpa-f64"].values()),
            "mean_abs": sum(g.abs().mean().item() for g in runs["sdpa-f64"].values())
            / len(QUESTIONS),
        },
        "output_files_sha256": files,
    }
    args.summary.write_text(json.dumps(summary, indent=1) + "\n", encoding="utf-8")
    print("gradient limit", summary["gradients"]["limit"], "largest", summary["gradients"]["largest"])
    print(f"wrote {args.summary}")


if __name__ == "__main__":
    main()
