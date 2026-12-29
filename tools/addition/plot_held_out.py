"""Draw the held-out result for the README, from results/addition/held-out.json.

    python3 tools/addition/plot_held_out.py

Writes docs/images/held-out-light.svg and docs/images/held-out-dark.svg. It needs only
Python's standard library. It draws saved numbers and works out nothing new.
"""

import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RESULT = ROOT / "results/addition/held-out.json"
IMAGES = ROOT / "docs/images"

TASKS = [
    ("sums", "Two-digit sums"),
    ("subtraction", "Two-digit subtraction"),
    ("copying", "Copying a number"),
    ("language", "Simple language questions"),
]
COLOURS = {
    "light": {
        "surface": "#ffffff",
        "ink": "#191919",
        "muted": "#666666",
        "grid": "#e7e7e7",
        "random": "#8a8a8a",
        "chosen": "#257de0",
        "other": "#f47230",
    },
    "dark": {
        "surface": "#0d1117",
        "ink": "#efefef",
        "muted": "#9c9c9c",
        "grid": "#2a2f37",
        "random": "#8b8b8b",
        "chosen": "#338ced",
        "other": "#e76624",
    },
}
WIDTH, LEFT, RIGHT = 860, 216, 800
TOP, ROW = 118, 88
# Height of each kind of mark within a row.
CHOSEN, OTHER, RANDOM = 18, 40, 67
DOT = 2.2


def x_of(accuracy):
    return LEFT + accuracy * (RIGHT - LEFT)


def text(x, y, words, colour, size=13, weight=400, anchor="start", halo=None):
    # A halo in the background colour keeps a number readable on top of a grid line.
    edge = f'stroke="{halo}" stroke-width="4" paint-order="stroke" ' if halo else ""
    return (
        f'<text x="{x:.1f}" y="{y:.1f}" fill="{colour}" font-size="{size}" {edge}'
        f'font-weight="{weight}" text-anchor="{anchor}">{words}</text>'
    )


def circle(x, y, colour, surface):
    return f'<circle cx="{x:.1f}" cy="{y:.1f}" r="6" fill="{colour}" stroke="{surface}" stroke-width="2"/>'


def diamond(x, y, colour, surface):
    points = f"{x:.1f},{y - 7.5:.1f} {x + 7.5:.1f},{y:.1f} {x:.1f},{y + 7.5:.1f} {x - 7.5:.1f},{y:.1f}"
    return f'<polygon points="{points}" fill="{colour}" stroke="{surface}" stroke-width="2"/>'


def swarm(accuracies, y, colour):
    """One dot for each random set. Sets with nearly the same accuracy share a column."""
    columns, out = {}, []
    for accuracy in sorted(accuracies):
        columns.setdefault(round(x_of(accuracy) / (2 * DOT)), []).append(accuracy)
    tallest = max(map(len, columns.values()))
    step = min(2 * DOT, 27 / tallest)
    for members in columns.values():
        for place, accuracy in enumerate(members):
            offset = (place - (len(members) - 1) / 2) * step
            out.append(
                f'<circle cx="{x_of(accuracy):.1f}" cy="{y + offset:.1f}" r="{DOT}" '
                f'fill="{colour}" fill-opacity="0.55"/>'
            )
    return out


def draw(result, colours):
    c = colours
    main, other = result["mean_ablation"]["tasks"], result["secondary"]["other_group"]["tasks"]
    bottom = TOP + ROW * len(TASKS)
    height = bottom + 48
    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {height}" width="{WIDTH}" '
        f'height="{height}" role="img" font-family="system-ui, -apple-system, \'Segoe UI\', sans-serif">',
        "<title>Accuracy on held-out questions with 117 of 116,736 neurons switched off</title>",
        f'<rect width="{WIDTH}" height="{height}" fill="{c["surface"]}"/>',
        text(24, 34, "Accuracy with 117 of 116,736 neurons switched off", c["ink"], 18, 600),
        text(24, 56, "Qwen2.5-0.5B, held-out questions, mean ablation", c["muted"]),
    ]
    # Legend.
    y = 90
    out += [circle(30, y, c["chosen"], c["surface"]), text(42, y + 4.5, "The chosen group", c["ink"])]
    out += [diamond(186, y, c["other"], c["surface"]), text(199, y + 4.5, "A different group", c["ink"])]
    out += [
        f'<circle cx="{x}" cy="{y + dy}" r="{DOT}" fill="{c["random"]}"/>'
        for x, dy in ((334, -2), (339, 2), (344, -2))
    ]
    out.append(text(354, y + 4.5, "200 random groups, one dot each", c["ink"]))
    out.append(f'<path d="M590 {y - 8}V{y + 8}" stroke="{c["ink"]}" stroke-width="1.5"/>')
    out.append(text(599, y + 4.5, "Nothing switched off", c["ink"]))

    for tick in range(0, 101, 25):
        x = x_of(tick / 100)
        out.append(f'<path d="M{x:.1f} {TOP}V{bottom}" stroke="{c["grid"]}"/>')
        out.append(text(x, bottom + 20, f"{tick}%", c["muted"], 12, anchor="middle"))
    for row, (task, name) in enumerate(TASKS):
        top = TOP + row * ROW
        out.append(f'<path d="M24 {top}H{RIGHT}" stroke="{c["grid"]}"/>')
        before = main[task]["baseline_accuracy"]
        out.append(text(24, top + 38, name, c["ink"], 14, 600))
        note = f"{100 * before:.1f}% before" + ("; secondary check" if task == "subtraction" else "")
        out.append(text(24, top + 58, note, c["muted"], 12))
        drops = main[task]["relative_drop"]
        random = [
            before * (1 - drop)
            for kind in ("layer_matched", "size_matched")
            for drop in drops[kind]["values"]
        ]
        assert len(random) == 200
        out += swarm(random, top + RANDOM, c["random"])
        x = x_of(before)
        out.append(f'<path d="M{x:.1f} {top + 6}V{top + ROW - 5}" stroke="{c["ink"]}" stroke-width="1.5"/>')
        for tasks, mark, colour, lane in (
            (main, circle, "chosen", CHOSEN),
            (other, diamond, "other", OTHER),
        ):
            accuracy = tasks[task]["accuracy"]
            x = x_of(accuracy)
            out.append(mark(x, top + lane, c[colour], c["surface"]))
            words = f"{100 * accuracy:.1f}%".replace(".0%", "%")
            # Next to the mark, or outside the plot where the marks are crowded.
            beside = x_of(1) if accuracy > 0.9 else x
            out.append(text(beside + 12, top + lane + 4.5, words, c["ink"], 13, 600, halo=c["surface"]))
    out.append(f'<path d="M24 {bottom}H{RIGHT}" stroke="{c["grid"]}"/>')
    out.append(text((LEFT + RIGHT) / 2, bottom + 40, "Questions answered correctly", c["muted"], 12, anchor="middle"))
    return "\n".join([*out, "</svg>"]) + "\n"


def main():
    result = json.loads(RESULT.read_text(encoding="utf-8"))
    IMAGES.mkdir(parents=True, exist_ok=True)
    for mode, colours in COLOURS.items():
        path = IMAGES / f"held-out-{mode}.svg"
        path.write_text(draw(result, colours), encoding="utf-8")
        print(f"wrote {path.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
