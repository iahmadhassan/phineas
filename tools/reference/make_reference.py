"""Run the official Hugging Face Qwen2 and save its outputs as reference data.

Three variants are run on the same prompts:

  eager-f32  the reference that the Rust code is compared with
  sdpa-f32   the same model with PyTorch's other attention implementation
  sdpa-f64   a more exact answer, used to see how far off each f32 run is

For each prompt this saves the token ids, the logits at every position, and the
value entering `down_proj` for every MLP neuron at every position.

Developers only. The Rust tool never needs Python.
"""

import argparse
import gc
import hashlib
import json
import platform
from importlib.metadata import version
from pathlib import Path

import torch
from huggingface_hub import snapshot_download
from safetensors.torch import save_file
from torch.overrides import TorchFunctionMode
from transformers import AutoModelForCausalLM, AutoTokenizer

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent

MODEL_ID = "Qwen/Qwen2.5-0.5B"
REVISION = "060db6499f32faf8b98477b0a26969ef7d8b9987"
MODEL_FILES = ["config.json", "tokenizer.json", "tokenizer_config.json", "model.safetensors"]
VARIANTS = {
    "eager-f32": ("eager", torch.float32),
    "sdpa-f32": ("sdpa", torch.float32),
    "sdpa-f64": ("sdpa", torch.float64),
}
PACKAGES = ["torch", "transformers", "tokenizers", "safetensors", "huggingface-hub", "numpy"]


def sha256(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def cpu_name():
    try:
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                return line.split(":", 1)[1].strip()
    except OSError:
        pass
    return platform.processor()


def remove_float32_casts(model):
    """Make a float64 model compute in float64 throughout.

    Transformers forces float32 in three places whatever the model's dtype:
    the rotary embedding, RMSNorm, and the softmax in eager attention. The first
    two are replaced here with the same formulas in float64. The third is avoided
    by using sdpa.
    """
    config = model.config
    assert config.rope_parameters["rope_type"] == "default"
    dim = getattr(config, "head_dim", None) or config.hidden_size // config.num_attention_heads
    exponent = torch.arange(0, dim, 2, dtype=torch.float64) / dim
    inv_freq = 1.0 / (config.rope_parameters["rope_theta"] ** exponent)

    def rotary(x, position_ids):
        freqs = position_ids[..., None].double() * inv_freq
        emb = torch.cat((freqs, freqs), dim=-1)
        return emb.cos(), emb.sin()

    def rms_norm(norm):
        def forward(x):
            variance = x.pow(2).mean(-1, keepdim=True)
            return norm.weight * (x * torch.rsqrt(variance + norm.variance_epsilon))

        return forward

    model.model.rotary_emb.forward = rotary
    norms = [m for m in model.modules() if type(m).__name__ == "Qwen2RMSNorm"]
    assert len(norms) == 2 * config.num_hidden_layers + 1
    for norm in norms:
        norm.forward = rms_norm(norm)


class NoFloat32(TorchFunctionMode):
    """Fail if any operation returns a float32 tensor."""

    def __torch_function__(self, func, types, args=(), kwargs=None):
        out = func(*args, **(kwargs or {}))
        if isinstance(out, torch.Tensor) and out.dtype == torch.float32:
            raise AssertionError(f"float32 result from {func} in the float64 run")
        return out


def run_variant(name, model_dir, prompts, out_dir):
    attention, dtype = VARIANTS[name]
    model = AutoModelForCausalLM.from_pretrained(
        model_dir, dtype=dtype, attn_implementation=attention, local_files_only=True
    ).eval()
    assert model.config._attn_implementation == attention
    assert all(p.dtype == dtype for p in model.parameters())
    if dtype == torch.float64:
        remove_float32_casts(model)

    captured = {}
    for index, layer in enumerate(model.model.layers):
        # The input of down_proj is act(gate_proj(x)) * up_proj(x).
        layer.mlp.down_proj.register_forward_pre_hook(
            lambda _module, args, index=index: captured.__setitem__(index, args[0].detach().clone())
        )

    out_dir = out_dir / name
    out_dir.mkdir(parents=True, exist_ok=True)
    files = {}
    for prompt in prompts:
        captured.clear()
        ids = torch.tensor([prompt["input_ids"]])
        with torch.inference_mode():
            if dtype == torch.float64:
                with NoFloat32():
                    logits = model(input_ids=ids, use_cache=False).logits
            else:
                logits = model(input_ids=ids, use_cache=False).logits
        activations = torch.stack([captured[i][0] for i in range(len(model.model.layers))])
        expected = (model.config.num_hidden_layers, ids.shape[1], model.config.intermediate_size)
        assert activations.shape == expected, activations.shape
        assert logits.dtype == activations.dtype == dtype
        assert logits.isfinite().all() and activations.isfinite().all()
        path = out_dir / f"{prompt['id']}.safetensors"
        save_file(
            {
                "input_ids": ids[0],
                "logits": logits[0].contiguous().clone(),
                "activations": activations.contiguous(),  # [layer, token, neuron]
            },
            path,
        )
        files[f"{name}/{path.name}"] = sha256(path)
        print(f"  {name:10} {prompt['id']:15} {ids.shape[1]:4} tokens", flush=True)
    del model
    gc.collect()
    return files


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--threads", type=int, default=8)
    parser.add_argument("--out", type=Path, default=ROOT / "results/raw/reference")
    args = parser.parse_args()
    torch.set_num_threads(args.threads)

    model_dir = Path(snapshot_download(MODEL_ID, revision=REVISION, allow_patterns=MODEL_FILES))
    assert model_dir.name == REVISION, model_dir

    prompt_file = HERE / "prompts.jsonl"
    prompts = [json.loads(line) for line in prompt_file.read_text(encoding="utf-8").splitlines()]
    tokenizer = AutoTokenizer.from_pretrained(model_dir, local_files_only=True)
    for prompt in prompts:
        prompt["input_ids"] = tokenizer(prompt["text"])["input_ids"]

    files = {}
    for name in VARIANTS:
        files |= run_variant(name, model_dir, prompts, args.out)

    metadata = {
        "model": MODEL_ID,
        "revision": REVISION,
        "model_files_sha256": {f: sha256(model_dir / f) for f in MODEL_FILES},
        "threads": torch.get_num_threads(),
        "python": platform.python_version(),
        "packages": {p: version(p) for p in PACKAGES},
        "platform": platform.platform(),
        "cpu": cpu_name(),
        "torch_cpu_capability": torch.backends.cpu.get_cpu_capability(),
        "torch_mkl": torch.backends.mkl.is_available(),
        "torch_onednn": torch.backends.mkldnn.is_available(),
        "prompts_sha256": sha256(prompt_file),
        "lockfile_sha256": sha256(HERE / "uv.lock"),
        "prompts": [
            {"id": p["id"], "label": p["label"], "tokens": len(p["input_ids"])} for p in prompts
        ],
        "output_files_sha256": files,
    }
    path = args.out / "metadata.json"
    path.write_text(json.dumps(metadata, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"wrote {path}")


if __name__ == "__main__":
    main()
