import type { IBuffer, Terminal } from "@xterm/xterm";

/**
 * Double-click word selection that understands CJK text.
 *
 * xterm's default `wordSeparator` only knows ASCII punctuation, so in
 * 「雙擊選字的問題，你用一陣子後…，再給我看。」 the whole sentence is one
 * "word". Adding full-width punctuation to `wordSeparator` is not enough:
 * xterm 5.5's `_getWordAt` scans leftwards by looking at column `x - 1`,
 * which for a wide character is its zero-width trailing cell — and that cell
 * is never treated as a separator, so the selection still runs past every
 * full-width comma on the left. We replace `_getWordAt` with a column-based
 * scan that always inspects the head cell of a wide character.
 *
 * Behaviour otherwise follows xterm (and GNOME Terminal):
 *  - double-click on whitespace selects the run of whitespace (only when the
 *    caller allows whitespace-only selections, as xterm does);
 *  - double-click on a separator selects just that character;
 *  - words that wrap onto the previous / next line are joined.
 */
export const WORD_SEPARATOR =
  " ()[]{}',\"`" + // xterm default
  "，。、；：？！「」『』（）【】《》〈〉〔〕｛｝［］　"; // full-width CJK punctuation + ideographic space

export interface WordPosition {
  start: number;
  length: number;
}

export function findWordAt(
  buffer: IBuffer,
  cols: number,
  separators: string,
  coords: [number, number],
  allowWhitespaceOnlySelection: boolean,
  followWrappedLinesAbove = true,
  followWrappedLinesBelow = true,
): WordPosition | undefined {
  const [x0, y] = coords;
  if (x0 < 0 || x0 >= cols) return undefined;
  const line = buffer.getLine(y);
  if (!line) return undefined;

  const width = (x: number) => line.getCell(x)?.getWidth() ?? 1;
  const chars = (x: number) => line.getCell(x)?.getChars() ?? "";
  /** Column of the cell that holds the character covering column x. */
  const head = (x: number) => {
    while (x > 0 && width(x) === 0) x--;
    return x;
  };
  const isSpace = (x: number) => {
    const c = chars(x);
    return c === "" || c === " ";
  };
  const isSep = (x: number) => isSpace(x) || separators.includes(chars(x));

  let start = head(x0);
  let end = start + Math.max(width(start), 1) - 1;

  if (isSpace(start)) {
    if (!allowWhitespaceOnlySelection) return undefined;
    while (start > 0 && isSpace(head(start - 1))) start = head(start - 1);
    while (end + 1 < cols && isSpace(end + 1)) end++;
    return { start, length: end - start + 1 };
  }

  if (!isSep(start)) {
    while (start > 0) {
      const prev = head(start - 1);
      if (isSep(prev)) break;
      start = prev;
    }
    while (end + 1 < cols) {
      const next = end + 1;
      if (isSep(next)) break;
      end = next + Math.max(width(next), 1) - 1;
    }
  }

  let wordStart = start;
  let length = end - start + 1;

  // Join a word that continues from the end of the previous (wrapped) line.
  if (followWrappedLinesAbove && start === 0 && !isSep(0) && line.isWrapped) {
    const prevLine = buffer.getLine(y - 1);
    const last = prevLine ? lastWrappedCol(prevLine, cols) : cols - 1;
    if (prevLine && !isSepCell(prevLine.getCell(headOf(prevLine, last))?.getChars() ?? "", separators)) {
      const prev = findWordAt(buffer, cols, separators, [last, y - 1], false, true, false);
      if (prev) {
        const offset = cols - prev.start;
        wordStart -= offset;
        length += offset;
      }
    }
  }

  // Join a word that continues onto the next (wrapped) line.
  const nextLine = buffer.getLine(y + 1);
  if (followWrappedLinesBelow && nextLine?.isWrapped && end === lastWrappedCol(line, cols) && !isSep(head(end))) {
    if (!isSepCell(nextLine.getCell(0)?.getChars() ?? "", separators)) {
      const next = findWordAt(buffer, cols, separators, [0, y + 1], false, false, true);
      // Count the empty padding cell (if any) so the selection stays contiguous.
      if (next) length += cols - 1 - end + next.length;
    }
  }

  return { start: wordStart, length };
}

type Line = NonNullable<ReturnType<IBuffer["getLine"]>>;

function headOf(line: Line, x: number): number {
  while (x > 0 && line.getCell(x)?.getWidth() === 0) x--;
  return x;
}

/** Last column holding content on a line that wraps. When a wide character
 *  doesn't fit in the final column, xterm leaves that cell empty and moves
 *  the character to the next line, so the text really ends one column early. */
function lastWrappedCol(line: Line, cols: number): number {
  const last = cols - 1;
  if ((line.getCell(last)?.getChars() ?? "") === "" && line.getCell(last - 1)?.getWidth() === 0) {
    return last - 1;
  }
  return last;
}

function isSepCell(c: string, separators: string): boolean {
  return c === "" || c === " " || separators.includes(c);
}

/**
 * Install CJK-aware double-click selection on an opened terminal. Must be
 * called after `term.open()` (the selection service is created there). Falls
 * back silently to xterm's own behaviour if its internals ever change.
 */
export function installWordSelection(term: Terminal): void {
  term.options.wordSeparator = WORD_SEPARATOR;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const svc = (term as any)._core?._selectionService;
  if (!svc || typeof svc._getWordAt !== "function") {
    console.warn("wordSelect: xterm selection service not found; using default word selection");
    return;
  }
  svc._getWordAt = (
    coords: [number, number],
    allowWhitespaceOnlySelection: boolean,
    followWrappedLinesAbove = true,
    followWrappedLinesBelow = true,
  ) =>
    findWordAt(
      term.buffer.active,
      term.cols,
      term.options.wordSeparator ?? WORD_SEPARATOR,
      coords,
      allowWhitespaceOnlySelection,
      followWrappedLinesAbove,
      followWrappedLinesBelow,
    );
}
