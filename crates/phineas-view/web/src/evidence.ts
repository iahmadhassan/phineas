import type { Description } from "./data.ts";
import { make } from "./dom.ts";
import { percent } from "./format.ts";

const TASKS: Record<string, string> = {
  sums: "Sums",
  subtraction: "Subtract",
  copying: "Copy",
  language: "Language",
};

/** What the experiment found, and what it does not show. They always appear together. */
export function evidence(about: Description): HTMLElement[] {
  const { held_out: result, source, neurons } = about.chosen!;
  const size = neurons.length;
  const task = (name: string) => result.tasks.find((t) => t.task === name)!;
  const [sums, subtraction] = [task("sums"), task("subtraction")];
  const { value, low, high } = result.sums_net_drop;
  /** In a sentence, exactly nothing is "0%", and exactly everything "100%". */
  const plain = (share: number) => (share === 0 || share === 1 ? `${100 * share}%` : percent(share));
  const lost = 1 - sums.chosen_off / sums.before;

  const row = (name: string, of: (t: (typeof result.tasks)[number]) => number, kind = "") =>
    make(
      "tr",
      kind ? { class: kind } : {},
      make("th", { scope: "row" }, name),
      ...result.tasks.map((t) => make("td", {}, percent(of(t)).replace("%", ""))),
    );
  const limits = [
    `Subtraction fell too, from ${percent(subtraction.before)} to ${percent(subtraction.chosen_off)}.`,
    `They are not the only ones. Another ${size}, picked for being strong on sums, took sums to ${percent(sums.other_group_off)}.`,
    "The random groups were weak at the point where the model writes its answer, so beating them was easier than it looks.",
    "One model, and two-digit numbers only.",
    "This shows what is lost without them, not what they do.",
  ];
  return [
    make(
      "p",
      { class: "lead" },
      `Switching off these ${size} neurons took two-digit sums from ${plain(sums.before)} to ${plain(sums.chosen_off)}.`,
    ),
    make(
      "table",
      {},
      make("caption", {}, `Correct answers in %, on new questions. Random is the average of ${result.random_groups} groups.`),
      make(
        "thead",
        {},
        make(
          "tr",
          {},
          make("td"),
          ...result.tasks.map((t) => make("th", { scope: "col", title: t.name }, TASKS[t.task] ?? t.name)),
        ),
      ),
      make(
        "tbody",
        {},
        row("None off", (t) => t.before),
        row(`These ${size}`, (t) => t.chosen_off, "these"),
        row(`Another ${size}`, (t) => t.other_group_off),
        row(`Random ${size}`, (t) => t.random_mean),
        row("at worst", (t) => t.random_lowest, "under"),
      ),
    ),
    make(
      "p",
      {},
      `Sums lost ${plain(lost)} of their accuracy. Of two kinds of random group, the more harmful one took ` +
        `${percent(lost - value)} of it on average. The difference is ${percent(value)} (95% interval ${percent(low)} to ${percent(high)}).`,
    ),
    make(
      "p",
      { class: "quiet" },
      "Chosen on other questions, by how much more each was predicted to harm sums than copying or language. " +
        "Switched off means held at its average value. " +
        `Numbers from ${source}`,
    ),
    make("h3", {}, "Limits"),
    make("ul", {}, ...limits.map((l) => make("li", {}, l))),
  ];
}
