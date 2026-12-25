export type PythonLiteralResult =
  | { ok: true; value: unknown }
  | { ok: false; error: string };

class PythonLiteralParser {
  private pos = 0;

  constructor(private readonly text: string) {}

  parse(): unknown {
    this.skipWs();
    if (this.pos >= this.text.length) {
      throw new Error("value is empty");
    }
    const value = this.parseValue();
    this.skipWs();
    if (this.pos !== this.text.length) {
      throw new Error(`unexpected character '${this.text[this.pos]}' at position ${this.pos + 1}`);
    }
    return value;
  }

  private skipWs(): void {
    while (this.pos < this.text.length && /\s/.test(this.text[this.pos])) {
      this.pos += 1;
    }
  }

  private matchWord(word: string): boolean {
    if (!this.text.startsWith(word, this.pos)) return false;
    const next = this.text[this.pos + word.length] ?? "";
    if (/[A-Za-z0-9_]/.test(next)) return false;
    this.pos += word.length;
    return true;
  }

  private parseValue(): unknown {
    this.skipWs();
    if (this.pos >= this.text.length) throw new Error("unexpected end of value");
    if (this.matchWord("None")) return null;
    if (this.matchWord("True")) return true;
    if (this.matchWord("False")) return false;

    const char = this.text[this.pos];
    if (char === "'" || char === '"') return this.parseString(false);
    if (
      (char === "r" || char === "R") &&
      (this.text[this.pos + 1] === "'" || this.text[this.pos + 1] === '"')
    ) {
      this.pos += 1;
      return this.parseString(true);
    }
    if (char === "[") return this.parseSequence("[", "]");
    if (char === "(") return this.parseTuple();
    if (char === "{") return this.parseDict();
    if (char === "+" || char === "-" || char === "." || /[0-9]/.test(char)) {
      return this.parseNumber();
    }
    throw new Error(`unexpected character '${char}' at position ${this.pos + 1}`);
  }

  private parseNumber(): number {
    const rest = this.text.slice(this.pos);
    const match = /^[+-]?(?:0[xX][0-9a-fA-F_]+|0[oO][0-7_]+|0[bB][01_]+|(?:\d[\d_]*\.?[\d_]*|\.\d[\d_]*)(?:[eE][+-]?\d[\d_]*)?)/.exec(rest);
    if (!match) throw new Error(`invalid number at position ${this.pos + 1}`);
    const token = match[0];
    const next = rest[token.length] ?? "";
    if (/[A-Za-z_]/.test(next)) {
      throw new Error(`invalid number near '${token}${next}' at position ${this.pos + 1}`);
    }
    this.pos += token.length;
    const cleaned = token.replace(/_/g, "");
    const sign = cleaned.startsWith("-") ? -1 : 1;
    const unsigned = cleaned.replace(/^[+-]/, "");
    if (/^0[xX]/.test(unsigned)) {
      return sign * Number.parseInt(unsigned.slice(2), 16);
    }
    if (/^0[oO]/.test(unsigned)) {
      return sign * Number.parseInt(unsigned.slice(2), 8);
    }
    if (/^0[bB]/.test(unsigned)) {
      return sign * Number.parseInt(unsigned.slice(2), 2);
    }
    const value = Number(unsigned);
    if (Number.isNaN(value)) throw new Error(`invalid number '${token}'`);
    return sign * value;
  }

  private parseString(raw: boolean): string {
    const quote = this.text[this.pos];
    if (this.text[this.pos + 1] === quote && this.text[this.pos + 2] === quote) {
      this.pos += 3;
      return this.parseStringBody(quote.repeat(3), raw);
    }
    this.pos += 1;
    return this.parseStringBody(quote, raw);
  }

  private parseStringBody(delimiter: string, raw: boolean): string {
    let result = "";
    while (this.pos < this.text.length) {
      if (this.text.startsWith(delimiter, this.pos)) {
        this.pos += delimiter.length;
        return result;
      }
      const char = this.text[this.pos];
      if (char === "\n" && delimiter.length === 1) {
        throw new Error(`unterminated string at position ${this.pos + 1}`);
      }
      if (!raw && char === "\\") {
        this.pos += 1;
        if (this.pos >= this.text.length) throw new Error("unterminated escape sequence");
        const escape = this.text[this.pos];
        this.pos += 1;
        switch (escape) {
          case "n": result += "\n"; break;
          case "r": result += "\r"; break;
          case "t": result += "\t"; break;
          case "b": result += "\b"; break;
          case "f": result += "\f"; break;
          case "v": result += "\v"; break;
          case "a": result += "\x07"; break;
          case "\\": result += "\\"; break;
          case "'": result += "'"; break;
          case '"': result += '"'; break;
          case "0": result += "\0"; break;
          case "x": result += this.parseHexEscape(2); break;
          case "u": result += this.parseHexEscape(4); break;
          case "U": result += this.parseHexEscape(8); break;
          case "\n": break;
          default:
            result += `\\${escape}`;
            break;
        }
      } else {
        result += char;
        this.pos += 1;
      }
    }
    throw new Error("unterminated string");
  }

  private parseHexEscape(length: number): string {
    const hex = this.text.slice(this.pos, this.pos + length);
    if (!new RegExp(`^[0-9a-fA-F]{${length}}$`).test(hex)) {
      throw new Error(`invalid hex escape at position ${this.pos + 1}`);
    }
    this.pos += length;
    return String.fromCodePoint(Number.parseInt(hex, 16));
  }

  private parseSequence(open: string, close: string): unknown[] {
    if (this.text[this.pos] !== open) throw new Error(`expected '${open}'`);
    this.pos += 1;
    const values: unknown[] = [];
    this.skipWs();
    if (this.text[this.pos] === close) {
      this.pos += 1;
      return values;
    }
    while (true) {
      this.skipWs();
      if (this.text[this.pos] === close) {
        this.pos += 1;
        return values;
      }
      values.push(this.parseValue());
      this.skipWs();
      if (this.text[this.pos] === ",") {
        this.pos += 1;
        continue;
      }
      if (this.text[this.pos] === close) {
        this.pos += 1;
        return values;
      }
      throw new Error(`expected ',' or '${close}' at position ${this.pos + 1}`);
    }
  }

  private parseTuple(): unknown {
    if (this.text[this.pos] !== "(") throw new Error("expected '('");
    const start = this.pos;
    this.pos += 1;
    this.skipWs();
    if (this.text[this.pos] === ")") {
      this.pos += 1;
      return [];
    }
    const values: unknown[] = [];
    let hadComma = false;
    while (true) {
      this.skipWs();
      if (this.text[this.pos] === ")") {
        this.pos += 1;
        break;
      }
      values.push(this.parseValue());
      this.skipWs();
      if (this.text[this.pos] === ",") {
        hadComma = true;
        this.pos += 1;
        continue;
      }
      if (this.text[this.pos] === ")") {
        this.pos += 1;
        break;
      }
      this.pos = start;
      throw new Error(`expected ',' or ')' at position ${this.pos + 1}`);
    }
    if (!hadComma && values.length === 1) return values[0];
    return values;
  }

  private parseDict(): Record<string, unknown> {
    if (this.text[this.pos] !== "{") throw new Error("expected '{'");
    this.pos += 1;
    const result: Record<string, unknown> = {};
    this.skipWs();
    if (this.text[this.pos] === "}") {
      this.pos += 1;
      return result;
    }
    while (true) {
      this.skipWs();
      if (this.text[this.pos] === "}") {
        this.pos += 1;
        return result;
      }
      const key = this.parseValue();
      if (typeof key !== "string") {
        throw new Error(`map keys must be strings (position ${this.pos + 1})`);
      }
      this.skipWs();
      if (this.text[this.pos] !== ":") {
        throw new Error(`expected ':' after key at position ${this.pos + 1}`);
      }
      this.pos += 1;
      const value = this.parseValue();
      result[key] = value;
      this.skipWs();
      if (this.text[this.pos] === ",") {
        this.pos += 1;
        continue;
      }
      if (this.text[this.pos] === "}") {
        this.pos += 1;
        return result;
      }
      throw new Error(`expected ',' or '}' at position ${this.pos + 1}`);
    }
  }
}

export function parsePythonLiteral(text: string): PythonLiteralResult {
  try {
    return { ok: true, value: new PythonLiteralParser(text).parse() };
  } catch (error) {
    return {
      ok: false,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

export function formatPythonLiteral(value: unknown): string {
  if (value === null || value === undefined) return "None";
  if (typeof value === "boolean") return value ? "True" : "False";
  if (typeof value === "number") return JSON.stringify(value);
  if (typeof value === "string") return JSON.stringify(value);
  if (Array.isArray(value)) {
    return `[${value.map((item) => formatPythonLiteral(item)).join(", ")}]`;
  }
  if (typeof value === "object") {
    const entries = Object.entries(value as Record<string, unknown>).map(
      ([key, item]) => `${JSON.stringify(key)}: ${formatPythonLiteral(item)}`,
    );
    return `{${entries.join(", ")}}`;
  }
  return JSON.stringify(String(value));
}
