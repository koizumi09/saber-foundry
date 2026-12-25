import type { CanvasPin } from "./types";

export function nextBreakTupleLabel(outputs: CanvasPin[]): string {
  const used = new Set(
    outputs
      .map((pin) => (pin.label ?? "").trim())
      .filter((label) => label.length > 0),
  );
  let index = 0;
  while (used.has(`item${index}`)) index += 1;
  return `item${index}`;
}

export function removeBreakTupleOutputPin(
  pins: CanvasPin[],
  pinId: string,
): CanvasPin[] {
  const outputs = pins.filter(
    (pin) => pin.kind === "data" && pin.side === "output",
  );
  if (outputs.length <= 1) return pins;
  let ordinal = 0;
  return pins
    .filter((pin) => pin.id !== pinId)
    .map((pin) => {
      if (pin.kind === "data" && pin.side === "output") {
        const updated = { ...pin, ordinal };
        ordinal += 1;
        return updated;
      }
      return pin;
    });
}
