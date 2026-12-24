import { TRIM_MIN_DB } from './protocol';

export const UNITY_POS = 0.75;
export const MAX_DB = 12;

export const EXPONENT = MAX_DB / 20 / Math.log10(1 / UNITY_POS);
export const MAX_GAIN = 10 ** (MAX_DB / 20);

const sanitize = (pos: number): number => (Number.isFinite(pos) ? Math.min(1, Math.max(0, pos)) : 0);

export function posToGain(pos: number): number {
  const p = sanitize(pos);
  return p <= 0 ? 0 : (p / UNITY_POS) ** EXPONENT;
}

export function gainToPos(gain: number): number {
  if (!Number.isFinite(gain) || gain <= 0) return 0;
  const g = Math.min(gain, MAX_GAIN);
  return Math.min(1, Math.max(0, UNITY_POS * g ** (1 / EXPONENT)));
}

export function posToDb(pos: number): number {
  const p = sanitize(pos);
  return p <= 0 ? -Infinity : 20 * EXPONENT * Math.log10(p / UNITY_POS);
}

export function dbToPos(db: number): number {
  if (!Number.isFinite(db)) return 0;
  const d = Math.min(db, MAX_DB);
  return Math.min(1, Math.max(0, UNITY_POS * 10 ** (d / (20 * EXPONENT))));
}

export const gainToDb = (gain: number): number => (gain <= 0 ? -Infinity : 20 * Math.log10(gain));

export function trimPosToDb(pos: number, floorDb: number): number {
  return Math.max(posToDb(sanitize(pos) * UNITY_POS), floorDb);
}

export function trimDbToPos(db: number): number {
  if (!Number.isFinite(db)) return 0;
  return Math.min(1, Math.max(0, dbToPos(Math.min(db, 0)) / UNITY_POS));
}

export function volKnobToNorm(db: number, floorDb: number): number {
  if (!Number.isFinite(db) || db <= floorDb) return 0;
  const p0 = trimDbToPos(floorDb);
  return Math.min(1, Math.max(0, (trimDbToPos(db) - p0) / (1 - p0)));
}

export function volKnobFromNorm(n: number, floorDb: number): number {
  const c = Math.min(1, Math.max(0, Number.isFinite(n) ? n : 0));
  if (c <= 0) return floorDb;
  const p0 = trimDbToPos(floorDb);
  return Math.min(0, trimPosToDb(p0 + c * (1 - p0), floorDb));
}

export const VOL_CURVE = {
  toNorm: (db: number) => volKnobToNorm(db, TRIM_MIN_DB),
  fromNorm: (n: number) => volKnobFromNorm(n, TRIM_MIN_DB),
};

export const dbText = (db: number): string => `${formatDb(db, 0)} dB`;

export function formatDb(db: number, digits = 1): string {
  if (!Number.isFinite(db)) return db < 0 ? '-inf' : '+inf';
  const s = db.toFixed(digits);
  return db > 0 ? `+${s}` : s;
}
