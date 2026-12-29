import { Marked } from "marked";

// The cleaner takes inputs away, so a task keeps its box as a character.
const checkbox = ({ checked }: { checked: boolean }): string => (checked ? "☑ " : "☐ ");
const ENTITIES: Record<string, string> = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" };
const shown = (text: string) => text.replace(/[&<>"']/g, (c) => ENTITIES[c]!);

/** What an agent writes: a tag is part of the text. */
export const spoken = new Marked({
  gfm: true,
  breaks: true,
  renderer: { checkbox, html: ({ text, block }) => (block ? `<p>${shown(text.trim()).replaceAll("\n", "<br>")}</p>` : shown(text)) },
});

const FOREIGN = /<(?!\/?(?:a|abbr|b|blockquote|br|center|code|dd|del|details|div|dl|dt|em|h[1-6]|hr|i|img|ins|kbd|li|mark|ol|p|picture|pre|s|samp|small|source|span|strong|sub|summary|sup|table|tbody|td|tfoot|th|thead|tr|u|ul|var)\b[^<]*>)/gi;

/** Pull requests, issues and documents: HTML as GitHub takes it, but a tag it would drop stays readable. */
export const written = new Marked({
  gfm: true,
  breaks: true,
  renderer: { checkbox, html: ({ text }) => text.replace(/<!--[\s\S]*?(?:-->|$)/g, "").replace(FOREIGN, "&lt;") },
});
