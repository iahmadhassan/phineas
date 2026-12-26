"""Generate the tiny random Qwen2 model that the Rust tests run against.

Writes a model with random weights, a small tokenizer that uses the same text
pipeline as the real one, and the outputs that Hugging Face gives for a few
prompts. The result is committed, so the tests need neither Python nor a network.
"""

import json
from pathlib import Path

import torch
from huggingface_hub import hf_hub_download
from safetensors.torch import save_file
from tokenizers import AddedToken, Tokenizer, models, pre_tokenizers, trainers
from transformers import AutoModelForCausalLM, Qwen2Config, Qwen2ForCausalLM

from compare_reference import LIMIT_FACTOR
from make_reference import HERE, MODEL_ID, REVISION, ROOT, remove_float32_casts

OUT = ROOT / "crates/phineas-core/tests/fixtures/tiny-qwen2"
SEED = 20261226
PROMPTS = [
    ("english", "English", "Bridges fail for many dull reasons."),
    ("urdu", "Urdu", "بارش کے بعد"),
    ("code", "Code", "if n % 2 == 0:\n    return n"),
    # Needs NFC: an e followed by a combining accent must become one character.
    ("mixed", "Mixed", "Cafe\u0301\t3 × ☕  = 7.50\n\nit's"),
    ("single-token", "Single token", "H"),
]


def make_tokenizer():
    """A small vocabulary behind Qwen's own normalizer, splitter and decoder."""
    path = hf_hub_download(MODEL_ID, "tokenizer.json", revision=REVISION, local_files_only=True)
    spec = json.loads(Path(path).read_text(encoding="utf-8"))
    spec["added_tokens"] = []
    spec["model"] |= {"vocab": {}, "merges": []}
    tokenizer = Tokenizer.from_str(json.dumps(spec))
    trainer = trainers.BpeTrainer(
        vocab_size=320,
        initial_alphabet=sorted(pre_tokenizers.ByteLevel.alphabet()),
        show_progress=False,
    )
    corpus = [json.loads(x)["text"] for x in (HERE / "prompts.jsonl").open(encoding="utf-8")]
    tokenizer.train_from_iterator(corpus, trainer)
    assert isinstance(tokenizer.model, models.BPE)
    tokenizer.add_special_tokens([AddedToken("<|endoftext|>", special=True, normalized=False)])
    return tokenizer


def run(model, ids):
    captured = []
    hooks = [
        layer.mlp.down_proj.register_forward_pre_hook(lambda _m, args: captured.append(args[0][0].clone()))
        for layer in model.model.layers
    ]
    with torch.inference_mode():
        logits = model(input_ids=torch.tensor([ids]), use_cache=False).logits[0]
    for hook in hooks:
        hook.remove()
    return logits.clone(), torch.stack(captured)


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    tokenizer = make_tokenizer()
    tokenizer.save(str(OUT / "tokenizer.json"))

    torch.manual_seed(SEED)
    # Sizes are all different so that a swapped dimension cannot go unnoticed.
    # Large weights make attention uneven, so mistakes there show up.
    config = Qwen2Config(
        vocab_size=tokenizer.get_vocab_size(),
        hidden_size=24,
        intermediate_size=40,
        num_hidden_layers=3,
        num_attention_heads=4,
        num_key_value_heads=2,
        max_position_embeddings=128,
        rms_norm_eps=1e-6,
        rope_parameters={"rope_type": "default", "rope_theta": 1_000_000.0},
        tie_word_embeddings=True,
        initializer_range=0.35,
    )
    model = Qwen2ForCausalLM(config)
    with torch.no_grad():
        # Transformers starts biases at 0 and norms at 1, which would hide mistakes.
        for name, parameter in model.named_parameters():
            if name.endswith("bias"):
                parameter.normal_(0, 0.5)
            elif "norm" in name:
                parameter.uniform_(0.5, 1.5)
    # The real model is stored in bf16, so this one is too.
    model.to(torch.bfloat16).save_pretrained(OUT)
    (OUT / "generation_config.json").unlink(missing_ok=True)

    def load(attention, dtype):
        loaded = AutoModelForCausalLM.from_pretrained(OUT, dtype=dtype, attn_implementation=attention)
        return loaded.eval()

    eager, sdpa = load("eager", torch.float32), load("sdpa", torch.float32)
    exact = load("sdpa", torch.float64)
    remove_float32_casts(exact)

    tensors, summary = {}, []
    errors = {"logits": [], "activations": []}
    with (OUT / "prompts.jsonl").open("w", encoding="utf-8") as f:
        for name, label, text in PROMPTS:
            f.write(json.dumps({"id": name, "text": text, "label": label}, ensure_ascii=False) + "\n")
    for name, _label, text in PROMPTS:
        ids = tokenizer.encode(text).ids
        logits, activations = run(eager, ids)
        for other in (eager, sdpa):
            pairs = zip(errors, run(other, ids), run(exact, ids))
            for key, a, b in pairs:
                errors[key].append((other is eager, (a.double() - b).abs()))
        tensors[f"{name}.input_ids"] = torch.tensor(ids)
        tensors[f"{name}.logits"] = logits
        tensors[f"{name}.activations"] = activations
        # What `phineas scan` should save, worked out here independently in f64.
        wide = activations.double()
        tensors[f"{name}.first"] = activations[:, 0].clone()
        tensors[f"{name}.last"] = activations[:, -1].clone()
        if len(ids) > 1:
            tensors[f"{name}.mean"] = wide[:, 1:].mean(1).float()
            tensors[f"{name}.mean_abs"] = wide[:, 1:].abs().mean(1).float()
        summary.append({"id": name, "tokens": len(ids)})

    # The same rule as docs/METHODS.md, pooled over prompts and layers.
    limits = {}
    for key, parts in errors.items():
        groups = [torch.cat([d.flatten() for e, d in parts if e == flag]) for flag in (True, False)]
        limits[key] = {
            "max": LIMIT_FACTOR * max(g.max().item() for g in groups),
            "mean": LIMIT_FACTOR * max(g.mean().item() for g in groups),
        }
    save_file(tensors, OUT / "expected.safetensors")
    expected = {"seed": SEED, "prompts": summary, "limits": limits}
    (OUT / "expected.json").write_text(json.dumps(expected, indent=2) + "\n")
    for path in sorted(OUT.iterdir()):
        print(f"{path.stat().st_size:8} {path.name}")
    print("total", sum(p.stat().st_size for p in OUT.iterdir()))
    print(json.dumps(expected))
    print("activation size", {k: float(v.abs().max()) for k, v in tensors.items() if "activations" in k})


if __name__ == "__main__":
    main()
