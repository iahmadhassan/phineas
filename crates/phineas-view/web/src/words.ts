/** The words for each kind of value: a plain name, the technical one, and a title. */
import type { MeasureName } from "./data.ts";

export interface Words {
  name: string;
  technical: string;
  /** What the picture shows. Follows "Layer 12: " in lower case. */
  title: string;
}

export const WORDS: Record<MeasureName, Words> = {
  mean_abs: {
    name: "Average strength",
    technical: "mean absolute activation",
    title: "How strongly each neuron reacted to this prompt",
  },
  mean: {
    name: "Average with sign",
    technical: "mean activation",
    title: "Average reaction of each neuron, with its sign",
  },
  first: {
    name: "First token",
    technical: "activation at the first token",
    title: "How each neuron reacted to the first token",
  },
  last: {
    name: "Last token",
    technical: "activation at the last token",
    title: "How each neuron reacted to the last token",
  },
};
