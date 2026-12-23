import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { flushSync } from 'svelte';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import Remote from '../components/Remote.svelte';
import { connect, disconnect, off, ON, power, TRIM_MIN_DB, type FakeSocket } from '../test/server';
import knob from '../../../design/vectors/volume-knob.json';
import { S } from './strings';

const TRAVEL_PX = 240;
const pos = (db: number): number => knob.points.find((p) => p.db === db)!.pos;
const dragPx = (from: number, to: number): number => (pos(to) - pos(from)) * TRAVEL_PX;

const card = (name: string): HTMLElement => screen.getByRole('region', { name: `${name} volume` });

async function drag(el: HTMLElement, up: number, release = true): Promise<void> {
  await fireEvent.pointerDown(el, { clientX: 50, clientY: 400, button: 0, pointerId: 1 });
  await fireEvent.pointerMove(el, { clientX: 50, clientY: 400 - up, pointerId: 1 });
  if (release) await fireEvent.pointerUp(el, { clientX: 50, clientY: 400 - up, pointerId: 1 });
}

describe('the phone view', () => {
  let ws: FakeSocket;

  beforeEach(() => {
    ws = connect(TRIM_MIN_DB, -30);
    render(Remote);
    power(ws, off(-40), ON);
    flushSync();
    ws.sent = [];
  });

  afterEach(() => {
    cleanup();
    disconnect();
  });

  it('dragging an off knob sends the dragged level as the return level and nothing else', async () => {
    await drag(card('Monitor'), dragPx(-40, -20));
    expect(ws.sent).toEqual([{ cmd: 'set_return_level', channel: 'main', db: -20 }]);
  });

  it('an off knob stays off and shows where On comes back to', async () => {
    await drag(card('Monitor'), dragPx(-40, -20));
    expect(card('Monitor').textContent).toContain('returns to -20 dB');
    expect(screen.getByRole('button', { name: S.monitorPower }).getAttribute('aria-pressed')).toBe('false');
  });

  it('sends nothing while an off knob is still being dragged', async () => {
    await drag(card('Monitor'), dragPx(-40, -20), false);
    expect(ws.sent).toEqual([]);
    expect(card('Monitor').textContent).toContain('returns to -20 dB');
  });

  it('never sends the floor for an off knob dragged all the way down', async () => {
    await drag(card('Monitor'), -10 * TRAVEL_PX);
    expect(ws.sent).toEqual([{ cmd: 'set_return_level', channel: 'main', db: TRIM_MIN_DB + 1 }]);
  });

  it('follows the server again once it has confirmed the dragged level', async () => {
    await drag(card('Monitor'), dragPx(-40, -20));
    power(ws, off(-20), ON);
    flushSync();
    power(ws, off(-12), ON);
    flushSync();
    expect(card('Monitor').textContent).toContain('returns to -12 dB');
  });

  it('dragging an on knob sets the live level', async () => {
    await drag(card('Phones'), dragPx(-30, -12));
    expect(ws.sent.length).toBeGreaterThan(0);
    for (const frame of ws.sent) expect(frame).toEqual({ cmd: 'set', param: 'phones_vol', db: -12 });
  });

  it('the power buttons send the opposite of what the server reports', async () => {
    await fireEvent.click(screen.getByRole('button', { name: S.monitorPower }));
    await fireEvent.click(screen.getByRole('button', { name: S.phonesPower }));
    expect(ws.sent).toEqual([
      { cmd: 'power', channel: 'main', on: true },
      { cmd: 'power', channel: 'phones', on: false },
    ]);
  });
});
