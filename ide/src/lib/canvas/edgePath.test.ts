import { describe, expect, it } from "vitest";
import {
  elbowPath,
  orthogonalRoute,
  smoothPathThrough,
} from "./edgePath";

describe("smooth wire path", () => {
  it("handles empty and single point inputs", () => {
    expect(smoothPathThrough([])).toBe("");
    expect(smoothPathThrough([{ x: 10, y: 20 }])).toBe("M 10 20");
  });

  it("produces cubic segments through every waypoint", () => {
    const path = smoothPathThrough([
      { x: 0, y: 0 },
      { x: 100, y: 80 },
      { x: 200, y: 0 },
    ]);
    expect(path.match(/C /g)).toHaveLength(2);
    expect(path.startsWith("M 0 0 C ")).toBe(true);
    expect(path.endsWith("200 0")).toBe(true);
    // First segment control points follow Catmull-Rom tangents.
    expect(path).toContain("C 16.666666666666668 13.333333333333334");
  });

  it("passes straight through two points", () => {
    const path = smoothPathThrough([
      { x: 0, y: 0 },
      { x: 60, y: 0 },
    ]);
    expect(path).toBe("M 0 0 C 10 0, 50 0, 60 0");
  });
});

describe("orthogonal routing", () => {
  it("routes a straight horizontal wire directly", () => {
    expect(
      orthogonalRoute({ x: 0, y: 20 }, [], { x: 120, y: 20 }),
    ).toEqual([
      { x: 0, y: 20 },
      { x: 120, y: 20 },
    ]);
  });

  it("uses a clean Z route for normal left-to-right wires", () => {
    expect(
      orthogonalRoute({ x: 0, y: 0 }, [], { x: 200, y: 100 }),
    ).toEqual([
      { x: 0, y: 0 },
      { x: 100, y: 0 },
      { x: 100, y: 100 },
      { x: 200, y: 100 },
    ]);
  });

  it("detours around the source when the target is behind it", () => {
    expect(
      orthogonalRoute({ x: 300, y: 0 }, [], { x: 100, y: 0 }),
    ).toEqual([
      { x: 300, y: 0 },
      { x: 340, y: 0 },
      { x: 340, y: 50 },
      { x: 60, y: 50 },
      { x: 60, y: 0 },
      { x: 100, y: 0 },
    ]);
  });

  it("routes through waypoints with axis-aligned consecutive segments", () => {
    const route = orthogonalRoute(
      { x: 0, y: 0 },
      [{ x: 100, y: 100 }],
      { x: 200, y: 0 },
    );
    expect(route[0]).toEqual({ x: 0, y: 0 });
    expect(route[route.length - 1]).toEqual({ x: 200, y: 0 });
    expect(route).toContainEqual({ x: 100, y: 100 });
    for (let index = 1; index < route.length; index += 1) {
      expect(
        route[index].x === route[index - 1].x ||
          route[index].y === route[index - 1].y,
      ).toBe(true);
    }
  });

  it("removes collinear and duplicate points", () => {
    expect(
      orthogonalRoute(
        { x: 0, y: 0 },
        [
          { x: 50, y: 0 },
          { x: 100, y: 0 },
        ],
        { x: 100, y: 0 },
      ),
    ).toEqual([
      { x: 0, y: 0 },
      { x: 100, y: 0 },
    ]);
  });

  it("renders rounded elbow corners like Excalidraw", () => {
    const path = elbowPath([
      { x: 0, y: 0 },
      { x: 110, y: 0 },
      { x: 110, y: 200 },
      { x: 190, y: 200 },
    ]);
    expect(path).toBe(
      "M 0 0 L 94 0 Q 110 0, 110 16 L 110 184 Q 110 200, 126 200 L 190 200",
    );
  });

  it("clamps corner radius on short segments", () => {
    const path = elbowPath([
      { x: 0, y: 0 },
      { x: 20, y: 0 },
      { x: 20, y: 20 },
    ]);
    expect(path).toBe("M 0 0 L 10 0 Q 20 0, 20 10 L 20 20");
  });
});
