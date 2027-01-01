/** A plain text cut into its words and its `http(s)` addresses, so that only those become links. */
export function linkParts(text: string): Array<{ text: string; href?: string }> {
  return text
    .split(/(https?:\/\/[^\s<>"]*[^\s<>".,;:!?)\]}])/)
    .filter(Boolean)
    .map((part) => (/^https?:\/\//.test(part) ? { text: part, href: part } : { text: part }));
}
