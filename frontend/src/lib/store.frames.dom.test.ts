import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { connect, disconnect, type FakeSocket } from '../test/server';
import { store } from './store.svelte';
import type { OscSettings, Param, SpeakerPlugSettingsIn } from './protocol';

const plug: SpeakerPlugSettingsIn = {
  enabled: true,
  kind: 'custom',
  host: '',
  switch_id: 0,
  on_url: 'http://plug.example.lan/on',
  off_url: 'http://plug.example.lan/off',
  username: '',
  warmup_ms: 1000,
  off_delay_ms: 100,
  timeout_ms: 1500,
};
const osc: OscSettings = { listen: '0.0.0.0:9000', targets: ['192.0.2.7:9001'] };

const actions: [string, () => void, unknown][] = [
  ['loadPreset', () => store.loadPreset('a'), { cmd: 'load_preset', name: 'a' }],
  ['importPreset', () => store.importPreset('a', '{}'), { cmd: 'import_preset', name: 'a', text: '{}' }],
  ['savePreset', () => store.savePreset('a'), { cmd: 'save_preset', name: 'a' }],
  ['listPresets', () => store.listPresets(), { cmd: 'list_presets' }],
  ['deletePreset', () => store.deletePreset('a'), { cmd: 'delete_preset', name: 'a' }],
  ['renamePreset', () => store.renamePreset('a', 'b'), { cmd: 'rename_preset', name: 'a', to: 'b' }],
  ['setPresetInSimple', () => store.setPresetInSimple('a', false), { cmd: 'set_preset_in_simple', name: 'a', show: false }],
  ['power', () => store.power('phones', false), { cmd: 'power', channel: 'phones', on: false }],
  ['setReturnLevel', () => store.setReturnLevel('main', -17.6), { cmd: 'set_return_level', channel: 'main', db: -18 }],
  ['setSpeakerPlug', () => store.setSpeakerPlug(plug), { cmd: 'set_speaker_plug', settings: plug }],
  ['setOscSettings', () => store.setOscSettings(osc), { cmd: 'set_osc_settings', settings: osc }],
  ['testSpeakerPlug', () => store.testSpeakerPlug(true), { cmd: 'test_speaker_plug', on: true }],
  ['refreshPlug', () => store.refreshPlug(), { cmd: 'refresh_speaker_plug' }],
  ['setLabel', () => store.setLabel(3, { name: 'Vox', color: null }), { cmd: 'set_label', ch: 3, label: { name: 'Vox', color: null } }],
  ['setLabel clearing', () => store.setLabel(3, null), { cmd: 'set_label', ch: 3, label: null }],
];

describe('the frame each store action sends', () => {
  let ws: FakeSocket;

  beforeEach(() => {
    vi.useFakeTimers();
    ws = connect();
  });

  afterEach(() => {
    disconnect();
    vi.useRealTimers();
  });

  it.each(actions)('%s', (_name, act, frame) => {
    act();
    expect(ws.sent).toEqual([frame]);
  });

  it('set sends the parameter as it is', () => {
    const p: Param = { param: 'mix_pan', bus: 0, ch: 1, value: -0.5 };
    store.set(p, true);
    expect(ws.sent).toEqual([{ cmd: 'set', ...p }]);
  });

  it('a queued value that is cancelled is never sent', () => {
    store.set({ param: 'main_vol', db: -10 });
    store.set({ param: 'main_vol', db: -5 });
    store.cancelPending({ param: 'main_vol', db: 0 });
    vi.advanceTimersByTime(100);
    expect(ws.sent).toEqual([{ cmd: 'set', param: 'main_vol', db: -10 }]);
  });

  it.each(['input', 'output'] as const)('setEq on an %s clamps and names each value', (kind) => {
    store.setEq(kind, 0, 1, { mode: 2, bypass: true, freq_hz: 99999.4, gain_db: -99, bw_oct: 99 }, true);
    const at = { cmd: 'set', ch: 0, band: 1 };
    expect(ws.sent).toEqual([
      { ...at, param: `${kind}_eq_mode`, mode: 2 },
      { ...at, param: `${kind}_eq_bypass`, on: true },
      { ...at, param: `${kind}_eq_freq`, hz: 20000 },
      { ...at, param: `${kind}_eq_gain`, db: -20 },
      { ...at, param: `${kind}_eq_bw`, octaves: 10 },
    ]);
  });

  it('power and the return level are not sent before the first snapshot', () => {
    store.c.state = null;
    store.power('main', true);
    store.setReturnLevel('main', -10);
    store.set({ param: 'main_vol', db: 0 }, true);
    expect(ws.sent).toEqual([]);
  });
});
