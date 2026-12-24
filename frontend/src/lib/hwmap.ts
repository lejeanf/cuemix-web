import type { ParamName } from './protocol';

export type Tab = 'mixer' | 'input' | 'output' | 'reverb' | 'probe';

export function visibleTabs(o: { online: boolean; reverbWritable: boolean; probe: boolean }): Tab[] {
  const t: Tab[] = ['mixer', 'input', 'output'];
  if (!o.online || o.reverbWritable) t.push('reverb');
  if (o.probe) t.push('probe');
  return t;
}

export const HW_READ_ONLY_PARAMS: ReadonlySet<ParamName> = new Set<ParamName>([
  'gate_bypass',
  'gate_threshold',
  'gate_attack',
  'gate_release',
  'comp_bypass',
  'comp_threshold',
  'comp_attack',
  'comp_release',
  'comp_ratio',
  'comp_makeup',
  'reverb_decay',
  'reverb_damping',
  'reverb_predelay',
  'reverb_width',
  'reverb_preset',
  'sample_rate',
  'clock_source',
]);

export const isHwReadOnly = (p: ParamName): boolean => HW_READ_ONLY_PARAMS.has(p);
