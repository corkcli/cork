// The string fields of a JSON object that is still being written, as a model
// streams a tool call's input: `{"file_path":"a.ts","new_string":"hel`
// reads as { file_path: "a.ts", new_string: "hel" }. This is what lets an
// edit be watched as it is typed, before the tool runs.

export function partialStrings(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  let i = text.indexOf("{");
  if (i < 0) return out;
  i += 1;
  const n = text.length;

  const skipSpace = () => {
    while (i < n && /\s/.test(text[i])) i += 1;
  };

  /** A string starting at text[i] === '"'; returns the value and whether it closed. */
  const readString = (): [string, boolean] => {
    i += 1;
    let value = "";
    while (i < n) {
      const ch = text[i];
      if (ch === '"') {
        i += 1;
        return [value, true];
      }
      if (ch === "\\") {
        if (i + 1 >= n) return [value, false];
        const esc = text[i + 1];
        if (esc === "u") {
          const hex = text.slice(i + 2, i + 6);
          if (hex.length < 4 || !/^[0-9a-fA-F]{4}$/.test(hex)) return [value, false];
          value += String.fromCharCode(parseInt(hex, 16));
          i += 6;
          continue;
        }
        value += esc === "n" ? "\n" : esc === "t" ? "\t" : esc === "r" ? "\r" : esc === "b" ? "\b" : esc === "f" ? "\f" : esc;
        i += 2;
        continue;
      }
      value += ch;
      i += 1;
    }
    return [value, false];
  };

  /** Skip a non-string value (number, bool, null, array, object). */
  const skipValue = () => {
    let depth = 0;
    while (i < n) {
      const ch = text[i];
      if (ch === '"') {
        readString();
        continue;
      }
      if (ch === "{" || ch === "[") depth += 1;
      else if (ch === "}" || ch === "]") {
        if (depth === 0) return;
        depth -= 1;
      } else if (ch === "," && depth === 0) return;
      i += 1;
    }
  };

  while (i < n) {
    skipSpace();
    if (text[i] === ",") {
      i += 1;
      continue;
    }
    if (text[i] !== '"') return out;
    const [key, keyDone] = readString();
    if (!keyDone) return out;
    skipSpace();
    if (text[i] !== ":") return out;
    i += 1;
    skipSpace();
    if (i >= n) return out;
    if (text[i] === '"') {
      const [value, done] = readString();
      out[key] = value;
      if (!done) return out;
    } else {
      skipValue();
    }
  }
  return out;
}
