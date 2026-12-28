"""Write the prompts of the two-digit addition experiment, from a fixed seed.

docs/METHODS.md says what each set is for. The questions go to
results/addition/prompts/. The ordinary text is from Wikipedia and has its own licence,
so it goes to results/raw/, which is not in git. A summary with the SHA-256 of every
file goes to results/addition/prompts.json, so anyone can check that they made the same
prompts.

Nothing here prints a held-out prompt.
"""

import argparse
import hashlib
import json
import random
import re
from importlib.metadata import version
from pathlib import Path

import pyarrow.parquet as pq
from huggingface_hub import hf_hub_download
from tokenizers import Tokenizer

from language_items import questions as language_questions

ROOT = Path(__file__).resolve().parent.parent.parent
SEED = 20261226
MODEL = ("Qwen/Qwen2.5-0.5B", "060db6499f32faf8b98477b0a26969ef7d8b9987")
WIKITEXT = ("Salesforce/wikitext", "b08601e04326c79dfdd32d625aee71d232d685c3")
SPLITS = ["find", "validation", "held-out"]
SUMS = {"find": 200, "validation": 200, "held-out": 300}
LANGUAGE = {
    "past tense": {"find": 54, "validation": 54, "held-out": 108},
    "capital": {"find": 24, "validation": 24, "held-out": 48},
    "kind": {"find": 22, "validation": 22, "held-out": 44},
}
TEXTS = {"find": 32, "validation": 32, "held-out": 48}
# WikiText's own splits share no article, so each of ours uses one of them.
WIKITEXT_SPLIT = {"find": "train", "validation": "validation", "held-out": "test"}
TEXT_TOKENS = 128

# Worked examples and question for each kind of number prompt.
NUMBERS = {
    "sums": ("12 + 35 = 47\n64 + 3 = 67\n", "{a} + {b} = ", lambda a, b: a + b),
    "copying": ("12 | 35 = 12\n64 | 3 = 64\n", "{a} | {b} = ", lambda a, b: a),
    "sums-in-words": ("12 plus 35 is 47\n64 plus 3 is 67\n", "{a} plus {b} is ", lambda a, b: a + b),
    "subtraction": ("47 - 35 = 12\n67 - 3 = 64\n", "{a} - {b} = ", lambda a, b: a - b),
}


def probed_pairs():
    """The pairs seen in the throwaway check of baseline accuracy.

    The loop repeats that script exactly, because all three sets came from one
    random stream.
    """
    rng = random.Random(1)
    seen = set()
    for low_a, high_a, low_b, high_b, cap in [
        (10, 90, 1, 9, 99),
        (10, 89, 10, 89, 99),
        (10, 99, 10, 99, 999),
    ]:
        pairs = set()
        while len(pairs) < 200:
            a, b = rng.randint(low_a, high_a), rng.randint(low_b, high_b)
            if a + b <= cap:
                pairs.add((a, b))
        seen |= {tuple(sorted(pair)) for pair in pairs}
    return seen


def cut(items, sizes):
    """Give each split its own part of a list."""
    out, start = {}, 0
    for split in SPLITS:
        size = sizes.get(split, 0)
        out[split] = items[start : start + size]
        assert len(out[split]) == size, f"only {len(items)} items"
        start += size
    return out


def sum_pairs(rng):
    excluded = probed_pairs() | {(12, 35)}
    pairs = [(a, b) for a in range(10, 90) for b in range(a, 90) if a + b <= 99]
    pairs = [pair for pair in pairs if pair not in excluded]
    rng.shuffle(pairs)
    return cut([(a, b) if rng.random() < 0.5 else (b, a) for a, b in pairs], SUMS)


def subtraction_pairs(rng):
    pairs = [(a, b) for a in range(10, 100) for b in range(10, a + 1) if (a, b) != (47, 35)]
    rng.shuffle(pairs)
    return cut(pairs, SUMS | {"find": 0})


def number_prompts(kind, pairs):
    examples, question, answer = NUMBERS[kind]
    return [
        {
            "id": f"{kind}-{a}-{b}",
            "group": f"{a}-{b}",
            "examples": examples,
            "question": question.format(a=a, b=b),
            "answer": str(answer(a, b)),
        }
        for a, b in pairs
    ]


def language_prompts(rng):
    by_type = {}
    for kind, key, examples, question, answer in language_questions():
        by_type.setdefault(kind, {})
        assert key not in by_type[kind], f"{key} is listed twice"
        assert question + answer not in examples, f"{key} is a worked example"
        name = f"{kind}-{key}".replace(" ", "-").lower()
        by_type[kind][key] = {
            "id": name,
            "group": name,
            "examples": examples,
            "question": question,
            "answer": answer,
        }
    out = {split: [] for split in SPLITS}
    for kind, sizes in LANGUAGE.items():
        items = list(by_type[kind].values())
        rng.shuffle(items)
        for split, part in cut(items, sizes).items():
            out[split] += part
    return out


def plain(text):
    """Undo WikiText's spacing around punctuation."""
    text = re.sub(r" @([-,.])@ ", r"\1", text)
    text = re.sub(r" ([,.;:!?%)\]])", r"\1", text)
    text = re.sub(r"([(\[$£]) ", r"\1", text)
    text = re.sub(r" ('(?:s|t|re|ve|ll|d|m)\b)", r"\1", text)
    text = re.sub(r'" ([^"]*?) "', r'"\1"', text)
    return re.sub(r" +", " ", text).strip()


def articles(path):
    """Yield (title, text) for each article, without headings."""
    title, body = None, []
    for line in pq.read_table(path)["text"].to_pylist():
        heading = re.fullmatch(r" = ([^=].*[^=]) = \n", line)
        if heading:
            if title:
                yield title, "\n".join(body)
            title, body = heading[1], []
        elif title and line.strip() and not line.startswith(" ="):
            body.append(plain(line))
    if title:
        yield title, "\n".join(body)


def text_prompts(rng, tokenizer, paths):
    out, titles = {}, set()
    for split in SPLITS:
        usable = {}
        for title, body in articles(paths[split]):
            ids = tokenizer.encode(body).ids[:TEXT_TOKENS]
            text = tokenizer.decode(ids)
            # Cutting can split a character or a token, so check the round trip.
            if len(ids) == TEXT_TOKENS and tokenizer.encode(text).ids == ids:
                usable.setdefault(title, text)
        chosen = rng.sample(sorted(usable), TEXTS[split])
        assert not titles & set(chosen), "an article is in two splits"
        titles |= set(chosen)
        out[split] = [
            {"id": f"text-{split}-{i}", "group": f"text-{split}-{i}", "text": usable[title]}
            for i, title in enumerate(chosen)
        ]
    return out


def check(prompts, tokenizer):
    """No question in two splits, and no token that spans two parts of a prompt."""
    seen = {}
    for split, kinds in prompts.items():
        for kind, items in kinds.items():
            assert len({item["id"] for item in items}) == len(items)
            for item in items:
                if kind == "text":
                    key = item["text"]
                elif kind in ("sums", "copying", "sums-in-words"):
                    key = ("pair", *sorted(map(int, item["group"].split("-"))))
                else:
                    key = (kind, item["group"])
                assert seen.setdefault(key, split) == split, f"{kind}: repeated in two splits"
                if kind != "text":
                    parts = [item[k] for k in ("examples", "question", "answer")]
                    whole = tokenizer.encode("".join(parts)).ids
                    assert whole == [i for part in parts for i in tokenizer.encode(part).ids]


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--questions", type=Path, default=ROOT / "results/addition/prompts")
    parser.add_argument("--texts", type=Path, default=ROOT / "results/raw/addition/prompts")
    parser.add_argument("--summary", type=Path, default=ROOT / "results/addition/prompts.json")
    args = parser.parse_args()

    tokenizer = Tokenizer.from_file(hf_hub_download(MODEL[0], "tokenizer.json", revision=MODEL[1]))
    parquet = {
        split: hf_hub_download(
            WIKITEXT[0],
            f"wikitext-2-raw-v1/{name}-00000-of-00001.parquet",
            repo_type="dataset",
            revision=WIKITEXT[1],
        )
        for split, name in WIKITEXT_SPLIT.items()
    }

    # A separate stream for each kind, so that changing one leaves the others alone.
    def stream(name):
        return random.Random(f"{SEED}/{name}")

    sums, subtraction = sum_pairs(stream("sums")), subtraction_pairs(stream("subtraction"))
    language = language_prompts(stream("language"))
    text = text_prompts(stream("text"), tokenizer, parquet)
    prompts = {}
    for split in SPLITS:
        prompts[split] = {
            "sums": number_prompts("sums", sums[split]),
            "copying": number_prompts("copying", sums[split]),
            "language": language[split],
            "text": text[split],
        }
        if split != "find":
            prompts[split]["sums-in-words"] = number_prompts("sums-in-words", sums[split])
            prompts[split]["subtraction"] = number_prompts("subtraction", subtraction[split])
    check(prompts, tokenizer)

    files = {}
    for split, kinds in prompts.items():
        for kind, items in kinds.items():
            folder = args.texts if kind == "text" else args.questions
            path = folder / split / f"{kind}.jsonl"
            path.parent.mkdir(parents=True, exist_ok=True)
            lines = [json.dumps(item, ensure_ascii=False) + "\n" for item in items]
            path.write_text("".join(lines), encoding="utf-8")
            files[f"{split}/{kind}.jsonl"] = {"prompts": len(items), "sha256": sha256(path)}
            print(f"{split:11} {kind:14} {len(items):4}")
    summary = {
        "seed": SEED,
        "tokenizer": {"model": MODEL[0], "revision": MODEL[1]},
        "text_source": {
            "dataset": WIKITEXT[0],
            "configuration": "wikitext-2-raw-v1",
            "revision": WIKITEXT[1],
            "licence": "CC BY-SA 3.0 and GFDL in the dataset's metadata; its description says "
            "CC BY-SA 4.0",
            "split_used": WIKITEXT_SPLIT,
            "files_sha256": {name: sha256(parquet[split]) for split, name in WIKITEXT_SPLIT.items()},
        },
        "probed_pairs_left_out": len(probed_pairs()),
        "packages": {p: version(p) for p in ("huggingface-hub", "pyarrow", "tokenizers")},
        "files": files,
    }
    args.summary.parent.mkdir(parents=True, exist_ok=True)
    args.summary.write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    print(f"wrote {args.summary}")


if __name__ == "__main__":
    main()
