import type { WirePoint } from "./types";

export const ELBOW_CORNER_RADIUS = 16;

const EPSILON = 0.01;

/**
 * Build a smooth cubic Bezier path that passes through every supplied point
 * using Catmull-Rom style tangents.
 */
export function smoothPathThrough(points: WirePoint[]): string {
  if (points.length === 0) return "";
  const first = points[0];
  if (points.length === 1) return `M ${first.x} ${first.y}`;

  let path = `M ${first.x} ${first.y}`;
  for (let index = 0; index < points.length - 1; index += 1) {
    const p0 = points[index === 0 ? 0 : index - 1];
    const p1 = points[index];
    const p2 = points[index + 1];
    const p3 = points[index + 2] ?? p2;
    const cp1x = p1.x + (p2.x - p0.x) / 6;
    const cp1y = p1.y + (p2.y - p0.y) / 6;
    const cp2x = p2.x - (p3.x - p1.x) / 6;
    const cp2y = p2.y - (p3.y - p1.y) / 6;
    path += ` C ${cp1x} ${cp1y}, ${cp2x} ${cp2y}, ${p2.x} ${p2.y}`;
  }
  return path;
}

function nearlyEqual(a: number, b: number): boolean {
  return Math.abs(a - b) <= EPSILON;
}

function samePoint(a: WirePoint, b: WirePoint): boolean {
  return nearlyEqual(a.x, b.x) && nearlyEqual(a.y, b.y);
}

function pointDistance(a: WirePoint, b: WirePoint): number {
  return Math.hypot(b.x - a.x, b.y - a.y);
}

function direction(delta: number): number {
  if (nearlyEqual(delta, 0)) return 0;
  return delta > 0 ? 1 : -1;
}

function simplifyOrthogonalPath(points: WirePoint[]): WirePoint[] {
  const deduped: WirePoint[] = [];
  for (const point of points) {
    if (deduped.length === 0 || !samePoint(deduped[deduped.length - 1], point)) {
      deduped.push(point);
    }
  }
  const result: WirePoint[] = [];
  for (const point of deduped) {
    while (result.length >= 2) {
      const a = result[result.length - 2];
      const b = result[result.length - 1];
      const sameX = nearlyEqual(a.x, b.x) && nearlyEqual(b.x, point.x);
      const sameY = nearlyEqual(a.y, b.y) && nearlyEqual(b.y, point.y);
      if (sameX && (b.y - a.y) * (point.y - b.y) >= 0) {
        result.pop();
      } else if (sameY && (b.x - a.x) * (point.x - b.x) >= 0) {
        result.pop();
      } else {
        break;
      }
    }
    result.push(point);
  }
  return result;
}

function autoOrthogonalRoute(source: WirePoint, target: WirePoint): WirePoint[] {
  if (nearlyEqual(source.y, target.y) && target.x >= source.x) {
    return [source, target];
  }
  if (target.x >= source.x) {
    const midX = (source.x + target.x) / 2;
    return simplifyOrthogonalPath([
      source,
      { x: midX, y: source.y },
      { x: midX, y: target.y },
      target,
    ]);
  }
  const outX = source.x + 40;
  const inX = target.x - 40;
  const midY = nearlyEqual(source.y, target.y)
    ? source.y + 50
    : (source.y + target.y) / 2;
  return simplifyOrthogonalPath([
    source,
    { x: outX, y: source.y },
    { x: outX, y: midY },
    { x: inX, y: midY },
    { x: inX, y: target.y },
    target,
  ]);
}

/**
 * Produce an axis-aligned route from source to target, routed through any
 * user waypoints. Consecutive points are always horizontal or vertical.
 */
export function orthogonalRoute(
  source: WirePoint,
  waypoints: WirePoint[],
  target: WirePoint,
): WirePoint[] {
  if (waypoints.length === 0) {
    return autoOrthogonalRoute(source, target);
  }
  const anchors = [source, ...waypoints, target];
  const result: WirePoint[] = [source];
  let previousAxis: "h" | "v" | null = null;
  let previousDirection = 0;

  for (let index = 0; index < anchors.length - 1; index += 1) {
    const a = anchors[index];
    const b = anchors[index + 1];
    if (samePoint(a, b)) continue;
    const lastGap = index === anchors.length - 2;

    if (nearlyEqual(a.x, b.x) || nearlyEqual(a.y, b.y)) {
      result.push(b);
      if (nearlyEqual(a.y, b.y)) {
        previousAxis = "h";
        previousDirection = direction(b.x - a.x);
      } else {
        previousAxis = "v";
        previousDirection = direction(b.y - a.y);
      }
      continue;
    }

    const dxDirection = direction(b.x - a.x);
    const dyDirection = direction(b.y - a.y);
    let firstAxis: "h" | "v";
    if (index === 0) {
      firstAxis = "h";
    } else if (lastGap) {
      const verticalReversal =
        previousAxis === "v" &&
        previousDirection !== 0 &&
        dyDirection === -previousDirection;
      firstAxis = verticalReversal ? "h" : "v";
    } else {
      firstAxis = previousAxis === "h" ? "v" : "h";
    }

    if (firstAxis === "h") {
      result.push({ x: b.x, y: a.y });
      result.push(b);
      previousAxis = "v";
      previousDirection = dyDirection;
    } else {
      result.push({ x: a.x, y: b.y });
      result.push(b);
      previousAxis = "h";
      previousDirection = dxDirection;
    }
  }

  return simplifyOrthogonalPath(result);
}

/**
 * Port of Excalidraw's generateElbowArrowShape: orthogonal route with rounded
 * quadratic corners using the same 16px corner radius.
 */
export function elbowPath(
  routePoints: readonly WirePoint[],
  radius = ELBOW_CORNER_RADIUS,
): string {
  if (routePoints.length === 0) return "";
  if (routePoints.length === 1) {
    return `M ${routePoints[0].x} ${routePoints[0].y}`;
  }

  const isJog = (index: number): boolean => {
    if (index < 2 || index > routePoints.length - 2) return false;
    const [a, b, c, d] = routePoints.slice(index - 2, index + 2);
    return (
      pointDistance(b, c) < 1 &&
      pointDistance(a, b) >= 1 &&
      pointDistance(c, d) >= 1 &&
      (b.x - a.x) * (d.x - c.x) + (b.y - a.y) * (d.y - c.y) > 0
    );
  };

  const points = routePoints.filter((_, index) => !isJog(index) && !isJog(index + 1));
  if (points.length === 1) {
    return `M ${points[0].x} ${points[0].y}`;
  }

  const subpoints: WirePoint[] = [];
  for (let index = 1; index < points.length - 1; index += 1) {
    const previous = points[index - 1];
    const point = points[index];
    const next = points[index + 1];
    const previousIsHorizontal =
      Math.abs(point.y - previous.y) < Math.abs(point.x - previous.x);
    const nextIsHorizontal =
      Math.abs(next.y - point.y) < Math.abs(next.x - point.x);
    const corner = Math.min(
      radius,
      pointDistance(point, next) / 2,
      pointDistance(point, previous) / 2,
    );

    if (previousIsHorizontal) {
      subpoints.push({
        x: point.x + (previous.x < point.x ? -corner : corner),
        y: point.y,
      });
    } else {
      subpoints.push({
        x: point.x,
        y: point.y + (previous.y < point.y ? -corner : corner),
      });
    }

    subpoints.push(point);

    if (nextIsHorizontal) {
      subpoints.push({
        x: point.x + (next.x < point.x ? -corner : corner),
        y: point.y,
      });
    } else {
      subpoints.push({
        x: point.x,
        y: point.y + (next.y < point.y ? -corner : corner),
      });
    }
  }

  const commands: string[] = [`M ${points[0].x} ${points[0].y}`];
  for (let index = 0; index < subpoints.length; index += 3) {
    const leadIn = subpoints[index];
    const corner = subpoints[index + 1];
    const leadOut = subpoints[index + 2];
    commands.push(`L ${leadIn.x} ${leadIn.y}`);
    commands.push(`Q ${corner.x} ${corner.y}, ${leadOut.x} ${leadOut.y}`);
  }
  const last = points[points.length - 1];
  commands.push(`L ${last.x} ${last.y}`);
  return commands.join(" ");
}
