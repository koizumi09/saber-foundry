import { describe, expect, it } from "vitest";
import {
  defaultLanguageVersion,
  defaultScriptFileName,
  isLanguageIdentifier,
  isLanguageKeyword,
  isNodeLanguage,
  parsePinType,
  pinTypeContainsMap,
  rustTypeForPinType,
  scriptExtension,
  validatePinTypeForLanguage,
} from "./languages";

describe("language helpers", () => {
  it("recognizes supported languages and script extensions", () => {
    expect(isNodeLanguage("python")).toBe(true);
    expect(isNodeLanguage("rust")).toBe(true);
    expect(isNodeLanguage("ruby")).toBe(false);
    expect(defaultLanguageVersion("python")).toBe("3.14");
    expect(defaultLanguageVersion("rust")).toMatch(/^\d+\.\d+$/);
    expect(scriptExtension("python")).toBe(".py");
    expect(scriptExtension("rust")).toBe(".rs");
    expect(defaultScriptFileName("add", "python")).toBe("add.py");
    expect(defaultScriptFileName("add", "rust")).toBe("add.rs");
    expect(defaultScriptFileName("", "rust")).toBe("");
  });

  it("validates identifiers and keywords per language", () => {
    expect(isLanguageIdentifier("add_one")).toBe(true);
    expect(isLanguageIdentifier("add-one")).toBe(false);
    expect(isLanguageKeyword("python", "class")).toBe(true);
    expect(isLanguageKeyword("python", "fn")).toBe(false);
    expect(isLanguageKeyword("rust", "fn")).toBe(true);
    expect(isLanguageKeyword("rust", "struct")).toBe(true);
    expect(isLanguageKeyword("rust", "match")).toBe(true);
  });
});

describe("canonical pin types", () => {
  it("parses nested types and ignores whitespace differences", () => {
    expect(parsePinType("list< map<string, int> >").ok).toBe(true);
    expect(parsePinType("map<int, string>").ok).toBe(false);
    expect(parsePinType("list<>").ok).toBe(false);
    expect(parsePinType("list<int>>").ok).toBe(false);
    expect(parsePinType("").ok).toBe(false);
  });

  it("maps canonical types to Rust types", () => {
    expect(rustTypeForPinType("bool")).toBe("bool");
    expect(rustTypeForPinType("int")).toBe("i64");
    expect(rustTypeForPinType("float")).toBe("f64");
    expect(rustTypeForPinType("string")).toBe("String");
    expect(rustTypeForPinType("bytes")).toBe("Vec<u8>");
    expect(rustTypeForPinType("any")).toBe("SaberValue");
    expect(rustTypeForPinType("list<int>")).toBe("Vec<i64>");
    expect(rustTypeForPinType("map<string, list<string>>")).toBe(
      "HashMap<String, Vec<String>>",
    );
    expect(rustTypeForPinType("list<")).toBeNull();
  });

  it("validates Rust pin types but leaves Python pin types free-form", () => {
    expect(validatePinTypeForLanguage("rust", "int")).toBeNull();
    expect(validatePinTypeForLanguage("rust", "map<string, int>")).toBeNull();
    expect(validatePinTypeForLanguage("rust", "list<")).toContain("Invalid type");
    expect(validatePinTypeForLanguage("rust", "custom-doc-type")).toContain(
      "unsupported type",
    );
    expect(validatePinTypeForLanguage("python", "custom-doc-type")).toBeNull();
    expect(parsePinType("queue").ok).toBe(true);
    expect(parsePinType("list<queue>").ok).toBe(false);
    expect(validatePinTypeForLanguage("rust", "queue")).toContain("resource type");
    expect(pinTypeContainsMap("list<int>")).toBe(false);
    expect(pinTypeContainsMap("list<map<string, int>>")).toBe(true);
  });
});
