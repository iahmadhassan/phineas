import { find } from "./dom.ts";

export interface Step {
  title: string;
  text: string;
  /** The part of the page that must be on the screen. */
  part: HTMLElement;
  /** What the step points at, in CSS pixels of the window. */
  target: () => DOMRect;
  /** Whether to draw a frame around it. A sheet has one already. */
  framed: boolean;
  /** Which side of the target to stand on, if there is room. */
  side: "above" | "below";
}

/** A cookie and not local storage, because the page has another port at each start, and
    cookies do not depend on the port. It holds nothing about the person or the scan. */
const SEEN = "phineas_guide=seen";
const YEAR = 365 * 24 * 60 * 60;

export function guideWasSeen(): boolean {
  return document.cookie.split("; ").includes(SEEN);
}

/** Up to three short notes that point at parts of the real page. */
export class Guide {
  readonly #steps: Step[];
  readonly #box = find("guide");
  readonly #next = find<HTMLButtonElement>("guide-next");
  #at = 0;
  #from: Element | null = null;

  constructor(steps: Step[]) {
    this.#steps = steps;
    this.#next.onclick = () => (this.#at + 1 < this.#steps.length ? this.#show(this.#at + 1) : this.close());
    const skip = find("guide-skip");
    skip.onclick = () => this.close();
    // On the whole page, because a person may click a square while the guide is open.
    addEventListener(
      "keydown",
      (e) => {
        if (!this.isOpen) return;
        if (e.key === "Escape") {
          e.stopImmediatePropagation(); // It must not clear the selection as well.
          this.close();
        } else if (e.key === "Tab" && this.#box.contains(document.activeElement)) {
          e.preventDefault();
          (document.activeElement === this.#next ? skip : this.#next).focus();
        }
      },
      { capture: true },
    );
    addEventListener("scroll", () => this.place(), { capture: true, passive: true });
  }

  get isOpen(): boolean {
    return !this.#box.hidden;
  }

  start(): void {
    document.cookie = `${SEEN}; path=/; max-age=${YEAR}; samesite=strict`;
    this.#from = document.activeElement;
    this.#show(0);
  }

  close(): void {
    this.#box.hidden = true;
    find("guide-target").hidden = true;
    if (this.#from instanceof HTMLElement) this.#from.focus();
  }

  /** Stand beside the target. Called again when the page moves or changes size. */
  place(): void {
    if (!this.isOpen) return;
    const step = this.#steps[this.#at]!;
    const target = step.target();
    const outline = find("guide-target");
    outline.hidden = !step.framed;
    const room = 6;
    const edges = {
      left: Math.max(2, target.left - room),
      top: Math.max(2, target.top - room),
      right: Math.min(innerWidth - 2, target.right + room),
      bottom: Math.min(innerHeight - 2, target.bottom + room),
    };
    Object.assign(outline.style, {
      left: `${edges.left}px`,
      top: `${edges.top}px`,
      width: `${Math.max(0, edges.right - edges.left)}px`,
      height: `${Math.max(0, edges.bottom - edges.top)}px`,
    });
    const { offsetWidth: width, offsetHeight: height } = this.#box;
    const within = (at: number, size: number, all: number) => Math.min(all - size - 8, Math.max(8, at));
    const gap = 14;
    const tops = { above: edges.top - height - gap, below: edges.bottom + gap };
    const other = step.side === "above" ? "below" : "above";
    const side = ([step.side, other] as const).find((s) => tops[s] === within(tops[s], height, innerHeight));
    // Without room on either side, it stands on the target, and has no arrow.
    this.#box.dataset["side"] = side ?? "on";
    const y = within(side ? tops[side] : innerHeight, height, innerHeight);
    const middle = (edges.left + edges.right) / 2;
    // Under a sheet, the free space is on the right.
    const x = within(side === "below" ? middle - 40 : middle - width / 2, width, innerWidth);
    Object.assign(this.#box.style, { left: `${x}px`, top: `${y}px` });
    // The arrow points at the middle of the target, also when the note had to move.
    this.#box.style.setProperty("--arrow", `${Math.max(16, Math.min(width - 16, middle - x))}px`);
  }

  #show(at: number): void {
    this.#at = at;
    const step = this.#steps[at]!;
    find("guide-title").textContent = step.title;
    find("guide-text").textContent = step.text;
    find("guide-count").textContent = `${at + 1} of ${this.#steps.length}`;
    this.#next.textContent = at + 1 < this.#steps.length ? "Next" : "Done";
    this.#box.hidden = false;
    const { top, bottom } = step.part.getBoundingClientRect();
    if (top < 0 || bottom > innerHeight) step.part.scrollIntoView({ block: "center" });
    this.place();
    this.#next.focus({ preventScroll: true });
  }
}
