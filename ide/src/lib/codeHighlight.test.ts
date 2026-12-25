import { describe, expect, it } from "vitest";
import {
  highlightCode,
  languageForPath,
  lineCount,
} from "./codeHighlight";

describe("languageForPath", () => {
  it("maps known Saber files to languages", () => {
    expect(languageForPath("nodes/calc.py")).toBe("python");
    expect(languageForPath("nodes/calc.rs")).toBe("rust");
    expect(languageForPath(".saber")).toBe("json");
    expect(languageForPath("nodes/.tests")).toBe("json");
    expect(languageForPath("flow.vars")).toBe("json");
    expect(languageForPath("flow.signals")).toBe("json");
    expect(languageForPath("flow.excalidraw")).toBe("json");
    expect(languageForPath("README.md")).toBe("markdown");
    expect(languageForPath("notes.txt")).toBe("text");
  });
});

describe("highlightCode", () => {
  it("escapes HTML and wraps Python tokens", () => {
    const html = highlightCode(
      'def add(x: int) -> int:\n    # comment\n    return x + 1\n',
      "python",
    );
    expect(html).toContain('<span class="tok-keyword">def</span>');
    expect(html).toContain('<span class="tok-function">add</span>');
    expect(html).toContain('<span class="tok-comment"># comment</span>');
    expect(html).toContain('<span class="tok-keyword">return</span>');
    expect(html).toContain('<span class="tok-number">1</span>');

    const escaped = highlightCode('x = "<script>"', "python");
    expect(escaped).toContain("&lt;script&gt;");
    expect(escaped).not.toContain("<script>");
  });

  it("highlights Python triple-quoted strings", () => {
    const html = highlightCode('"""doc\nstring"""', "python");
    expect(html).toContain(
      '<span class="tok-string">&quot;&quot;&quot;doc\nstring&quot;&quot;&quot;</span>',
    );
  });

  it("highlights Rust keywords, types, and comments", () => {
    const html = highlightCode(
      "// note\npub fn add(x: i64) -> i64 {\n    x + 1\n}",
      "rust",
    );
    expect(html).toContain('<span class="tok-comment">// note</span>');
    expect(html).toContain('<span class="tok-keyword">pub</span>');
    expect(html).toContain('<span class="tok-keyword">fn</span>');
    expect(html).toContain('<span class="tok-builtin">i64</span>');
  });

  it("distinguishes JSON keys from string values", () => {
    const html = highlightCode('{"name": "add", "count": 2, "ok": true}', "json");
    expect(html).toContain('<span class="tok-key">&quot;name&quot;</span>');
    expect(html).toContain('<span class="tok-string">&quot;add&quot;</span>');
    expect(html).toContain('<span class="tok-number">2</span>');
    expect(html).toContain('<span class="tok-keyword">true</span>');
  });

  it("keeps plain text escaped", () => {
    expect(highlightCode("a < b && c > d", "text")).toBe(
      "a &lt; b &amp;&amp; c &gt; d",
    );
  });
});

describe("lineCount", () => {
  it("counts lines including the trailing empty line", () => {
    expect(lineCount("")).toBe(1);
    expect(lineCount("one")).toBe(1);
    expect(lineCount("one\n")).toBe(2);
    expect(lineCount("one\ntwo\nthree")).toBe(3);
  });
});
