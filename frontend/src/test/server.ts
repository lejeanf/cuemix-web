import { vi } from 'vitest';
import { initialClientState } from '../lib/reducer';
import { store } from '../lib/store.svelte';
import { INPUT_EQ_BANDS, TRIM_MIN_DB, type ChannelPower, type MotuState, type ParamName, type ServerEvent } from '../lib/protocol';

export class FakeSocket {
  static readonly OPEN = 1;
  static last: FakeSocket;
  readyState = 1;
  sent: unknown[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((m: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;

  constructor() {
    FakeSocket.last = this;
  }
  send(text: string): void {
    this.sent.push(JSON.parse(text));
  }
  close(): void {}
  emit(ev: ServerEvent): void {
    this.onmessage?.({ data: JSON.stringify(ev) });
  }
}

export function snapshot(main = -20, phones = -30): MotuState {
  return {
    topology: { mixes: 1, mixer_inputs: 2, preamps: 0, mic_inputs: 0, routing_inputs: 0, routing_outputs: 0 },
    mixes: [{ name: 'Mix 1', channels: [] }],
    main: { db: main },
    preamps: [],
    input_eq: [Array.from({ length: INPUT_EQ_BANDS }, () => ({ mode: 0, bypass: false, freq_hz: 100, gain_db: 0, bw_oct: 1 }))],
    compressors: [],
    gates: [],
    output_eq: [],
    reverb: { decay: 0, damping: 0, predelay_ms: 0, width: 0, preset: 0 },
    routing: { matrix: [] },
    control_room: { dim: false, mono: false, speaker_b: false, talkback: false, phones_db: phones },
    output_trims: [],
    clock: { sample_rate: '48000', source: 'internal' },
  };
}

export function connect(main = -20, phones = -30, writable: ParamName[] = []): FakeSocket {
  vi.stubGlobal('WebSocket', FakeSocket);
  store.c = initialClientState();
  store.start();
  const ws = FakeSocket.last;
  ws.onopen?.();
  ws.emit({ event: 'snapshot', state: snapshot(main, phones), session: { active_preset: null, modified: false, connection: 'demo', writable } });
  ws.sent = [];
  return ws;
}

export function disconnect(): void {
  store.stop();
}

export function off(returnDb: number): ChannelPower {
  return { on: false, fading: null, return_db: returnDb };
}

export const ON: ChannelPower = { on: true, fading: null, return_db: null };

export function power(ws: FakeSocket, main: ChannelPower, phones: ChannelPower): void {
  ws.emit({ event: 'power', main: { ...main, plug: null }, phones: { ...phones, plug: null } });
}

export { TRIM_MIN_DB };
