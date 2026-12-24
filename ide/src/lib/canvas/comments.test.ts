import { describe, expect, it } from "vitest";
import {
  colorWithAlpha,
  commentBackgroundColor,
  commentBackgroundCss,
  commentStrokeColor,
  DEFAULT_AREA_BACKGROUND,
  DEFAULT_AREA_STROKE,
  DEFAULT_COMMENT_STROKE,
} from "./comments";
import type { CanvasComment } from "./types";

const base: CanvasComment = {
  id: "c",
  kind: "area",
  text: "# Area",
  x: 0,
  y: 0,
  width: 100,
  height: 80,
};

describe("canvas comment colors", () => {
  it("uses kind-specific defaults", () => {
    expect(commentStrokeColor(base)).toBe(DEFAULT_AREA_STROKE);
    expect(commentBackgroundColor(base)).toBe(DEFAULT_AREA_BACKGROUND);
    expect(commentStrokeColor({ ...base, kind: "label" })).toBe(DEFAULT_COMMENT_STROKE);
    expect(commentBackgroundColor({ ...base, kind: "label" })).toBe("transparent");
  });

  it("applies alpha to hex colors and preserves transparent", () => {
    expect(colorWithAlpha("#ff0000", 0.5)).toBe("rgba(255, 0, 0, 0.5)");
    expect(colorWithAlpha("#0f0", 0.25)).toBe("rgba(0, 255, 0, 0.25)");
    expect(colorWithAlpha("transparent", 0.5)).toBe("transparent");
    expect(commentBackgroundCss(base)).toBe("rgba(255, 249, 219, 0.14)");
  });

  it("uses stored colors when present", () => {
    const comment = { ...base, strokeColor: "#74c0fc", backgroundColor: "#d0ebff" };
    expect(commentStrokeColor(comment)).toBe("#74c0fc");
    expect(commentBackgroundColor(comment)).toBe("#d0ebff");
  });
});
