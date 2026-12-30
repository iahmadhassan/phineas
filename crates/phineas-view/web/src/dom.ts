export function find<T extends HTMLElement>(id: string): T {
  return document.getElementById(id) as T;
}

export type Child = Node | string;

/** A new element. Text from a scan only ever goes in as text, never as HTML. */
export function make(tag: string, attributes: Record<string, string> = {}, ...children: Child[]): HTMLElement {
  const element = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) element.setAttribute(name, value);
  element.append(...children);
  return element;
}
