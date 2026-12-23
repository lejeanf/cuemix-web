import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { flushSync } from 'svelte';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import ControlRoom from '../components/ControlRoom.svelte';
import { connect, disconnect, off, ON, power, type FakeSocket } from '../test/server';
import { S } from './strings';

const button = (name: string): HTMLElement => screen.getByRole('button', { name });

describe('the Control Room bar', () => {
  let ws: FakeSocket;

  beforeEach(() => {
    ws = connect(-20, -30);
    render(ControlRoom);
    power(ws, ON, off(-40));
    flushSync();
    ws.sent = [];
  });

  afterEach(() => {
    cleanup();
    disconnect();
  });

  it('the power buttons send the opposite of what the server reports', async () => {
    await fireEvent.click(button(`${S.monitor} ${S.powerOn}`));
    await fireEvent.click(button(`${S.phones} ${S.powerOff}`));
    expect(ws.sent).toEqual([
      { cmd: 'power', channel: 'main', on: false },
      { cmd: 'power', channel: 'phones', on: true },
    ]);
  });

  it('each switch sends its own frame', async () => {
    for (const name of [S.dim, S.mono, `${S.speakerAB}: speakers A`, S.talkback]) await fireEvent.click(button(name));
    expect(ws.sent).toEqual([
      { cmd: 'set', param: 'dim', on: true },
      { cmd: 'set', param: 'mono', on: true },
      { cmd: 'set', param: 'speaker_b', on: true },
      { cmd: 'set', param: 'talkback', on: true },
    ]);
  });

  it.each([
    [S.monitor, 'main_vol'],
    [S.phones, 'phones_vol'],
  ])('the %s slider sends the level it is moved and released at', async (name, param) => {
    const slider = screen.getByRole('slider', { name: `${name} level` });
    await fireEvent.input(slider, { target: { value: '500' } });
    await fireEvent.change(slider, { target: { value: '750' } });
    expect(ws.sent).toEqual([
      { cmd: 'set', param, db: -29 },
      { cmd: 'set', param, db: -12 },
    ]);
  });
});
