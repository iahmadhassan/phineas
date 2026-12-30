# Running on an NVIDIA GPU

GPU support is optional. An ordinary build uses the CPU and never needs CUDA.

## Build

You need an NVIDIA GPU, its driver, the
[CUDA toolkit](https://developer.nvidia.com/cuda-downloads) with `nvcc` on your `PATH`, and
a C++ compiler that your CUDA version supports. Then:

    cargo build --release --features cuda
    target/release/phineas scan --prompts prompts.jsonl --out scan --device cuda

The first build also compiles candle's GPU code, which took about 3.5 minutes here. If it
runs out of memory, limit how much is compiled at once with `CUDAFORGE_THREADS=4`.

The CPU is still the default. phineas uses a GPU only when you ask with `--device cuda`, and
stops with an error if it cannot. It never changes device by itself. With several GPUs it
takes the first one, and `CUDA_VISIBLE_DEVICES=1` picks another.

**Tested on one computer only:**

| Part | Version |
| --- | --- |
| GPU | GeForce RTX 3070 Laptop, 8 GB |
| Driver | 620.85.02 |
| CUDA toolkit | 13.4 (`nvcc` 13.4.92) |
| C++ compiler | gcc 16.2.1 |
| System | Fedora 44, x86-64 |
| Rust | 1.97.1 |

Other versions may work, but we have not tried them.

## If it does not work

| Message | What to do |
| --- | --- |
| `this build has no GPU support` | Build again with `--features cuda`, or use `--device cpu` |
| `no NVIDIA GPU found that can be used` | Check that `nvidia-smi` lists your GPU, or use `--device cpu` |
| `not enough GPU memory` | Close other programs that use the GPU, use shorter prompts, or use `--device cpu` |
| `error while loading shared libraries: libcu…` | See below |

**A build with CUDA does not start without the CUDA libraries and the NVIDIA driver, not even
with `--device cpu`.** The system looks for them before phineas starts, so phineas cannot
catch this. Install them, or use an ordinary build on computers without them.

## How fast is it?

Qwen2.5-0.5B on the computer above, against its 8-core CPU (i7-11800H). Loading the model
and writing files are not counted.

| Work | CPU, 8 threads on one run | CPU, 8 runs at once | GPU | GPU is faster by |
| --- | --- | --- | --- | --- |
| Scan 11 prompts, 659 tokens | 3.1 s | not measured | 0.33 s | 9.4 times |
| 60 questions, 4 conditions | 10.0 s | not measured | 1.24 s | 8.0 times |
| 300 questions, 4 conditions | 47 to 66 s | 26.4 s | 6.7 s | **4.0 times** |
| Gradients for 60 questions | 6.0 s | not measured | 0.52 s | 11.7 times |

A condition is no ablation, or 117 random neurons replaced by their means. The row with 300
questions is the median of five separate programs. The others are the median of five repeats
in one program. An untimed pass always came first.

- **For an experiment, expect 3.4 to 4 times, not 9.** Many runs at once, with one thread
  each, is the faster of the two ways we tried to use this CPU, and it is how the first
  experiment ran. The other rows use the slower way, so their ratios are higher. The 3.4 is
  from an earlier measurement of the 300 questions, with a prototype.
- **Loading** the model takes the CPU about 2 s. It takes the GPU about 1.5 s if it was just
  in use, about 3 s after a pause, and up to 5 s the first time. For a small scan that is
  most of the time, so the GPU gains much less.
- **This laptop's CPU slows down in long runs.** In the run we logged, its clock fell from
  about 2,300 to 800 MHz after about 100 seconds of full load, and the same work then took up
  to 74 s (78 s in another run). We do not know why. Heat or a power limit is likely. Because
  of this, the five programs in the 300-question row each started with the CPU below 50 °C,
  which helps the CPU. There it took 25 to 35 s. The GPU took 6.2 to 7.1 s in all its runs.
- **8 threads that share the GPU** were 1.4 times faster than one: 4.6 s instead of 6.6 s for
  the 300 questions. Work out gradients from one thread at a time.

**Memory.** Scans and ablation used about 2.5 GiB of GPU memory, and gradients 4.1 GiB, with
up to 221 tokens in one run. Longer runs need more. We took samples, so short peaks could be
missed. On the CPU the same gradients needed 4.2 GiB of ordinary memory.

## Is it right?

The GPU has to pass the same checks as the CPU, against Hugging Face, within the same
[frozen limits](METHODS.md#correctness). Packing is the exception: it compares packed
questions with the same questions one at a time, on the same device. The numbers are the
largest share of any limit used, so above 1 would fail.

| Check | CPU | GPU |
| --- | --- | --- |
| Unmodified model, 11 prompts | 0.41 | 0.37 |
| Neurons switched off, 8 cases | 0.69 | 0.47 |
| Gradients, 4 questions | 0.50 | 0.25 |
| Questions packed together, 500 questions | 0.56 | 0.57 |

On both, the top token agrees at all 659 positions, packing changes no answer, and two cases
that are wrong on purpose are rejected.

The two do not give exactly the same bits, because they round differently. So:

- Every saved result names its device. GPU results also name the GPU and its driver.
  Results without a device are from before this was recorded, and came from the CPU.
- An experiment stays on one device. Its steps refuse to go on from results that another
  device, another GPU model or another driver version made.

**CI does not test the GPU.** It has none, and only checks that everything works without
CUDA. This one command runs all the GPU checks by hand. It takes about 5 minutes once the
GPU code has been built:

    tools/check_gpu.sh

It needs the reference data from [tools/reference](../tools/reference/README.md).

## Known limits

- Ablation still happens on the CPU: the neurons are copied from the GPU, changed and
  copied back. Marking answers is also CPU work. Doing both on the GPU is a possible next
  step.
- Prompts over 270 tokens are [not verified](METHODS.md#longer-prompts-open) on either
  device.
