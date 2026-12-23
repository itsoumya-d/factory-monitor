/** Numbers as a person would say them. A unit never goes to the next line on its own. */

const trim = (v: number, digits: number) => v.toFixed(digits);

/** 27.1 m, 4.50 m, 90 cm. */
export function metres(v: number): string {
  const a = Math.abs(v);
  if (a >= 9.995) return `${trim(v, 1)}\u00a0m`;
  if (a >= 0.995) return `${trim(v, 2)}\u00a0m`;
  return `${Math.round(v * 100)}\u00a0cm`;
}

/** How far a size may be off, one word shorter than a sigma. */
export function giveOrTake(sigma: number): string {
  if (sigma >= 0.995) return `${trim(sigma, 1)}\u00a0m`;
  return `${Math.max(1, Math.round(sigma * 100))}\u00a0cm`;
}

export function kilos(v: number): string {
  if (v >= 10) return `${Math.round(v).toLocaleString("en-IN")}\u00a0kg`;
  return `${trim(v, 1).replace(/\.0$/, "")}\u00a0kg`;
}

export function watts(v: number): string {
  return v >= 1000 ? `${trim(v / 1000, 1).replace(/\.0$/, "")}\u00a0kW` : `${Math.round(v)}\u00a0W`;
}

export function wattHours(v: number): string {
  return v >= 1000 ? `${trim(v / 1000, 1).replace(/\.0$/, "")}\u00a0kWh` : `${Math.round(v)}\u00a0Wh`;
}

export function newtons(v: number): string {
  return v >= 10000 ? `${trim(v / 1000, 1).replace(/\.0$/, "")}\u00a0kN` : `${Math.round(v)}\u00a0N`;
}

/** A force as the weight that pulls just as hard. */
export function forceAsWeight(n: number): string {
  return kilos(n / 9.81);
}

export function percent(share: number): string {
  return `${Math.round(share * 100)}\u00a0%`;
}

/** 0:07, 12:40, 1:05:00. */
export function clock(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  const two = (n: number) => String(n).padStart(2, "0");
  const h = Math.floor(s / 3600);
  const m = Math.floor(s / 60) % 60;
  return h > 0 ? `${h}:${two(m)}:${two(s % 60)}` : `${m}:${two(s % 60)}`;
}

/** 45 minutes, 1 hour, 2.5 hours. */
export function duration(minutes: number): string {
  if (minutes < 1) return "under a minute";
  if (Math.round(minutes) === 60) return "1 hour";
  if (minutes < 90) return minutes < 1.5 ? "1 minute" : `${Math.round(minutes)} minutes`;
  return `${Math.round(minutes / 30) / 2} hours`;
}

export function times(n: number): string {
  return n === 0 ? "never" : n === 1 ? "once" : n === 2 ? "twice" : `${n} times`;
}

export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`;
}

/**
 * A typed length in metres. Takes "1.3", "1,3", "1.3 m", "130 cm", "4 ft" and "4'3".
 * `null` when it is no length above zero.
 */
export function parseMetres(text: string): number | null {
  const t = text.trim().toLowerCase().replace(/,/g, ".");
  const feet = /^(\d+(?:\.\d+)?)\s*(?:ft|feet|foot|')\s*(?:(\d+(?:\.\d+)?)\s*(?:in|inch|inches|")?)?$/.exec(t);
  if (feet) {
    const v = Number(feet[1]) * 0.3048 + Number(feet[2] ?? 0) * 0.0254;
    return v > 0 ? round3(v) : null;
  }
  const m = /^(\d+(?:\.\d*)?|\.\d+)\s*(mm|cm|m|metres?|meters?)?$/.exec(t);
  if (!m) return null;
  const by = m[2] === "mm" ? 0.001 : m[2] === "cm" ? 0.01 : 1;
  const v = Number(m[1]) * by;
  return Number.isFinite(v) && v > 0 ? round3(v) : null;
}

const round3 = (v: number) => Math.round(v * 1000) / 1000;
