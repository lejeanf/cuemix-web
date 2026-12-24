use std::collections::BTreeMap;

use super::props::{P_INPUT_GAIN, P_INPUT_PAD};
use super::protocol::{Frame, Value, HEADER_LEN, STR32_LEN};
use crate::state::{DeviceInfo, Param, Topology, MIX_GAIN_MAX};

const P_FIRMWARE: u16 = 4;
const P_INPUT_NAMES: u16 = 6;
const P_OUTPUT_NAMES: u16 = 7;
const P_MODEL: u16 = 21;
const P_MIX_INPUT_STEREO: u16 = 1000;
const P_MIX_BUS_STEREO: u16 = 1001;
pub(crate) const P_MIX_FADER: u16 = 1016;
pub(crate) const P_MIX_PAN: u16 = 1017;
pub(crate) const P_MIX_SOLO: u16 = 1018;
pub(crate) const P_MIX_MUTE: u16 = 1019;

pub const MODEL_ULTRALITE_MK5: &str = "UL5E";

const MAX_MIXES: u16 = 16;
const MAX_CHANNELS: u16 = 64;
const MAX_PREAMPS: u16 = 16;

fn text(payload: &[u8]) -> String {
    let payload = &payload[..payload.len().min(STR32_LEN)];
    let end = payload
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(payload.len());
    String::from_utf8_lossy(&payload[..end]).trim().to_owned()
}

const MK5_MIXES: [&str; 7] = [
    "Main 1-2",
    "Line 3-4",
    "Line 5-6",
    "Line 7-8",
    "Line 9-10",
    "Phones",
    "Reverb",
];
const MK5_MIX_ORDER: [u8; 7] = [0, 5, 1, 2, 3, 4, 6];

fn mk5_input_names(mixer_inputs: usize) -> (Vec<String>, Vec<String>) {
    let mut mono: Vec<String> = vec!["Mic 1".into(), "Mic 2".into()];
    mono.extend((3..=8).map(|n| format!("Line {n}")));
    mono.extend(["S/PDIF 1".into(), "S/PDIF 2".into()]);
    mono.extend((1..=8).map(|n| format!("ADAT {n}")));
    let mut stereo = vec![String::new(); mono.len()];
    stereo[8] = "S/PDIF 1-2".into();
    for n in (1..=8).step_by(2) {
        stereo[9 + n] = format!("ADAT {n}-{}", n + 1);
    }
    for mix in &MK5_MIXES[..6] {
        mono.extend([format!("USB {mix} L"), format!("USB {mix} R")]);
        stereo.extend([format!("USB {mix}"), String::new()]);
    }
    mono.extend(["Reverb L".into(), "Reverb R".into()]);
    stereo.extend(["Reverb".into(), String::new()]);
    mono.resize(mixer_inputs, String::new());
    stereo.resize(mixer_inputs, String::new());
    (mono, stereo)
}

pub fn identify(frames: &[Vec<u8>]) -> Option<DeviceInfo> {
    let mut props: BTreeMap<u16, BTreeMap<u16, &[u8]>> = BTreeMap::new();
    for bytes in frames {
        let Some((head, payload)) = bytes.split_first_chunk::<HEADER_LEN>() else {
            continue;
        };
        let prop_id = u16::from_be_bytes([head[0], head[1]]);
        let index = u16::from_be_bytes([head[2], head[3]]);
        props.entry(prop_id).or_default().insert(index, payload);
    }
    let count = |p: u16, max: u16| -> Option<u16> {
        let n = props.get(&p)?.len().min(usize::from(max));
        u16::try_from(n).ok().filter(|&n| n > 0)
    };
    let flags = |p: u16, len: u16| -> Vec<bool> {
        props
            .get(&p)
            .map(|m| {
                m.values()
                    .take(usize::from(len))
                    .map(|v| v.first().is_some_and(|&b| b != 0))
                    .collect()
            })
            .unwrap_or_default()
    };
    let one_text = |p: u16| -> String {
        props
            .get(&p)
            .and_then(|m| m.get(&0))
            .map(|v| text(v))
            .unwrap_or_default()
    };

    let mixer_inputs = count(P_MIX_INPUT_STEREO, MAX_CHANNELS)?;
    let buses = count(P_MIX_BUS_STEREO, MAX_MIXES * 2)?;
    let preamps = count(P_INPUT_GAIN, MAX_PREAMPS)?;
    let topology = Topology {
        mixes: u8::try_from(buses / 2).ok().filter(|&m| m > 0)?,
        mixer_inputs,
        preamps,
        mic_inputs: count(P_INPUT_PAD, preamps)?,
        routing_inputs: count(P_INPUT_NAMES, MAX_CHANNELS)?,
        routing_outputs: count(P_OUTPUT_NAMES, MAX_CHANNELS)?,
    };
    let model = one_text(P_MODEL);
    let inputs = usize::from(topology.mixer_inputs);
    let mixes = usize::from(topology.mixes);
    let mk5 = model == MODEL_ULTRALITE_MK5 && mixes == MK5_MIXES.len();
    let (mut input_names, stereo_names) = if mk5 {
        mk5_input_names(inputs)
    } else {
        (vec![String::new(); inputs], vec![String::new(); inputs])
    };
    let (mix_names, mix_order) = if mk5 {
        (
            MK5_MIXES.iter().map(|m| (*m).to_owned()).collect(),
            MK5_MIX_ORDER.to_vec(),
        )
    } else {
        (vec![String::new(); mixes], Vec::new())
    };
    if let Some(names) = props.get(&P_INPUT_NAMES) {
        for (&i, payload) in names {
            let name = text(payload);
            if let Some(slot) = input_names.get_mut(usize::from(i)) {
                if !name.is_empty() {
                    *slot = name;
                }
            }
        }
    }
    Some(DeviceInfo {
        model,
        firmware: one_text(P_FIRMWARE),
        topology,
        input_names,
        stereo_names,
        mix_names,
        mix_order,
        stereo_inputs: flags(P_MIX_INPUT_STEREO, mixer_inputs),
        stereo_buses: flags(P_MIX_BUS_STEREO, buses),
    })
}

fn is_right_of_pair(stereo_inputs: &[bool], input: usize) -> bool {
    input % 2 == 1 && stereo_inputs.get(input - 1).copied().unwrap_or(false)
}

pub fn encode_mix(param: &Param, device: &DeviceInfo) -> Option<Frame> {
    let (mix, ch) = match *param {
        Param::MixVol { bus, ch, .. }
        | Param::MixPan { bus, ch, .. }
        | Param::MixMute { bus, ch, .. }
        | Param::MixSolo { bus, ch, .. } => (bus, ch),
        _ => return None,
    };
    if mix >= device.topology.mixes || ch >= device.topology.mixer_inputs {
        return None;
    }
    let inputs = usize::from(device.topology.mixer_inputs);
    let input = usize::from(ch);
    let left_bus = usize::from(mix) * 2;
    if !device.stereo_buses.get(left_bus).copied().unwrap_or(false) {
        return None;
    }
    let bus = left_bus + usize::from(is_right_of_pair(&device.stereo_inputs, input));
    let index = u16::try_from(bus * inputs + input).ok()?;
    let (prop_id, value) = match *param {
        Param::MixVol { gain, .. } if gain.is_finite() => {
            (P_MIX_FADER, Value::Fixed(gain.clamp(0.0, MIX_GAIN_MAX)))
        }
        Param::MixPan { value, .. } if value.is_finite() => (
            P_MIX_PAN,
            Value::Fixed((value.clamp(-1.0, 1.0) + 1.0) / 2.0),
        ),
        Param::MixMute { on, .. } => (P_MIX_MUTE, Value::U8(u8::from(on))),
        Param::MixSolo { on, .. } => (P_MIX_SOLO, Value::U8(u8::from(on))),
        _ => return None,
    };
    Some(Frame {
        prop_id,
        index,
        value,
    })
}

pub fn decode_mix(frame: &Frame, device: &DeviceInfo) -> Option<Param> {
    let inputs = usize::from(device.topology.mixer_inputs);
    if inputs == 0 {
        return None;
    }
    let idx = usize::from(frame.index);
    let (bus, input) = (idx / inputs, idx % inputs);
    let left_bus = bus - bus % 2;
    if !device.stereo_buses.get(left_bus).copied().unwrap_or(false) {
        return None;
    }
    if (bus % 2 == 1) != is_right_of_pair(&device.stereo_inputs, input) {
        return None;
    }
    let mix = u8::try_from(bus / 2).ok()?;
    if mix >= device.topology.mixes {
        return None;
    }
    let ch = u16::try_from(input).ok()?;
    match (frame.prop_id, &frame.value) {
        (P_MIX_FADER, Value::Fixed(g)) if g.is_finite() => Some(Param::MixVol {
            bus: mix,
            ch,
            gain: g.clamp(0.0, MIX_GAIN_MAX),
        }),
        (P_MIX_PAN, Value::Fixed(v)) if v.is_finite() => Some(Param::MixPan {
            bus: mix,
            ch,
            value: (v * 2.0 - 1.0).clamp(-1.0, 1.0),
        }),
        (P_MIX_SOLO, Value::U8(b)) => Some(Param::MixSolo {
            bus: mix,
            ch,
            on: *b != 0,
        }),
        (P_MIX_MUTE, Value::U8(b)) => Some(Param::MixMute {
            bus: mix,
            ch,
            on: *b != 0,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(prop_id: u16, index: u16, payload: &[u8]) -> Vec<u8> {
        let mut v = prop_id.to_be_bytes().to_vec();
        v.extend_from_slice(&index.to_be_bytes());
        v.extend_from_slice(payload);
        v
    }

    fn mk5_dump() -> Vec<Vec<u8>> {
        let mut d = vec![
            frame(P_MODEL, 0, b"UL5E\0"),
            frame(P_FIRMWARE, 0, b"2.0.8+2568\0\0\0\0"),
        ];
        for i in 0..32u16 {
            let stereo = [8, 10, 18, 20, 22, 24, 26, 28, 30].contains(&i);
            d.push(frame(P_MIX_INPUT_STEREO, i, &[u8::from(stereo)]));
        }
        for i in 0..14u16 {
            d.push(frame(P_MIX_BUS_STEREO, i, &[u8::from(i % 2 == 0)]));
        }
        for i in 0..8u16 {
            d.push(frame(P_INPUT_GAIN, i, &[0]));
        }
        for i in 0..2u16 {
            d.push(frame(P_INPUT_PAD, i, &[0]));
        }
        for i in 0..18u16 {
            d.push(frame(P_INPUT_NAMES, i, &[0; 32]));
        }
        for i in 0..22u16 {
            d.push(frame(P_OUTPUT_NAMES, i, &[0; 32]));
        }
        d
    }

    #[test]
    fn identifies_the_mk5_topology_and_names() {
        let info = identify(&mk5_dump()).expect("identified");
        assert_eq!(info.model, "UL5E");
        assert_eq!(info.firmware, "2.0.8+2568");
        assert_eq!(info.topology, Topology::ULTRALITE_MK5);
        assert_eq!(info.input_names.len(), 32);
        assert_eq!(info.input_names[0], "Mic 1");
        assert_eq!(info.input_names[2], "Line 3");
        assert_eq!(info.input_names[8], "S/PDIF 1");
        assert_eq!(info.input_names[10], "ADAT 1");
        assert_eq!(info.input_names[17], "ADAT 8");
        assert_eq!(info.input_names[18], "USB Main 1-2 L");
        assert_eq!(info.input_names[29], "USB Phones R");
        assert_eq!(info.input_names[30], "Reverb L");
        assert_eq!(info.stereo_names[8], "S/PDIF 1-2");
        assert_eq!(info.stereo_names[10], "ADAT 1-2");
        assert_eq!(info.stereo_names[16], "ADAT 7-8");
        assert_eq!(info.stereo_names[18], "USB Main 1-2");
        assert_eq!(info.stereo_names[28], "USB Phones");
        assert_eq!(info.stereo_names[30], "Reverb");
        assert_eq!(info.mix_order, vec![0, 5, 1, 2, 3, 4, 6]);
        assert_eq!(info.mix_names[0], "Main 1-2");
        assert_eq!(info.mix_names[5], "Phones");
        assert_eq!(info.mix_names[6], "Reverb");
        assert!(info.stereo_inputs[18] && !info.stereo_inputs[19]);
    }

    #[test]
    fn device_names_win_over_defaults() {
        let mut d = mk5_dump();
        let mut name = b"Synth".to_vec();
        name.resize(32, 0);
        d.push(frame(P_INPUT_NAMES, 2, &name));
        let info = identify(&d).expect("identified");
        assert_eq!(info.input_names[2], "Synth");
    }

    #[test]
    fn missing_counts_give_no_identity() {
        assert_eq!(identify(&[frame(P_MODEL, 0, b"UL5E\0")]), None);
        assert_eq!(identify(&[]), None);
    }

    #[test]
    fn unknown_model_counts_only() {
        let mut d = mk5_dump();
        d[0] = frame(P_MODEL, 0, b"XXXX\0");
        let info = identify(&d).expect("identified");
        assert_eq!(info.topology, Topology::ULTRALITE_MK5);
        assert!(info.input_names.iter().all(String::is_empty));
        assert!(info.mix_order.is_empty());
    }

    #[test]
    fn absurd_counts_and_names_are_clamped() {
        let mut d = vec![
            frame(P_MODEL, 0, &[b'A'; 5000]),
            frame(P_FIRMWARE, 0, &[b'B'; 5000]),
        ];
        for i in 0..5000u16 {
            for p in [
                P_MIX_INPUT_STEREO,
                P_MIX_BUS_STEREO,
                P_INPUT_GAIN,
                P_INPUT_PAD,
                P_OUTPUT_NAMES,
            ] {
                d.push(frame(p, i, &[1]));
            }
            d.push(frame(P_INPUT_NAMES, i, &[b'C'; 500]));
        }
        let info = identify(&d).expect("identified");
        let t = info.topology;
        assert_eq!(
            (t.mixes, t.mixer_inputs, t.preamps, t.mic_inputs),
            (16, 64, 16, 16)
        );
        assert_eq!((t.routing_inputs, t.routing_outputs), (64, 64));
        assert_eq!(info.input_names.len(), 64);
        assert_eq!(info.stereo_inputs.len(), 64);
        assert_eq!(info.stereo_buses.len(), 32);
        assert_eq!(info.mix_names.len(), 16);
        assert!(info.input_names.iter().all(|n| n.len() <= 32));
        assert!(info.model.len() <= 32 && info.firmware.len() <= 32);
    }

    #[test]
    fn mic_inputs_never_exceed_preamps() {
        let mut d = mk5_dump();
        for i in 2..12u16 {
            d.push(frame(P_INPUT_PAD, i, &[0]));
        }
        let info = identify(&d).expect("identified");
        assert_eq!((info.topology.preamps, info.topology.mic_inputs), (8, 8));
    }

    fn fixed(prop_id: u16, index: u16, v: f64) -> Frame {
        Frame {
            prop_id,
            index,
            value: Value::Fixed(v),
        }
    }

    #[test]
    fn mix_layout_is_bus_major_with_stereo_pairs_on_both_buses() {
        let info = identify(&mk5_dump()).expect("identified");
        assert_eq!(
            decode_mix(&fixed(P_MIX_FADER, 2, 1.0), &info),
            Some(Param::MixVol {
                bus: 0,
                ch: 2,
                gain: 1.0
            })
        );
        assert_eq!(decode_mix(&fixed(P_MIX_FADER, 32 + 2, 1.0), &info), None);
        assert_eq!(
            decode_mix(&fixed(P_MIX_FADER, 18, 0.5), &info),
            Some(Param::MixVol {
                bus: 0,
                ch: 18,
                gain: 0.5
            })
        );
        assert_eq!(decode_mix(&fixed(P_MIX_FADER, 19, 0.5), &info), None);
        assert_eq!(
            decode_mix(&fixed(P_MIX_FADER, 32 + 19, 1.0), &info),
            Some(Param::MixVol {
                bus: 0,
                ch: 19,
                gain: 1.0
            })
        );
        assert_eq!(
            decode_mix(&fixed(P_MIX_FADER, 10 * 32 + 28, 1.0), &info),
            Some(Param::MixVol {
                bus: 5,
                ch: 28,
                gain: 1.0
            })
        );
        assert_eq!(decode_mix(&fixed(P_MIX_FADER, 14 * 32, 1.0), &info), None);
    }

    #[test]
    fn mix_writes_mirror_the_read_layout() {
        let info = identify(&mk5_dump()).expect("identified");
        for p in [
            Param::MixVol {
                bus: 0,
                ch: 2,
                gain: 1.0,
            },
            Param::MixVol {
                bus: 0,
                ch: 18,
                gain: 0.5,
            },
            Param::MixVol {
                bus: 0,
                ch: 19,
                gain: 0.25,
            },
            Param::MixVol {
                bus: 5,
                ch: 28,
                gain: 1.0,
            },
            Param::MixPan {
                bus: 1,
                ch: 3,
                value: -1.0,
            },
            Param::MixPan {
                bus: 1,
                ch: 3,
                value: 0.0,
            },
            Param::MixMute {
                bus: 6,
                ch: 0,
                on: true,
            },
            Param::MixSolo {
                bus: 2,
                ch: 31,
                on: false,
            },
        ] {
            let f = encode_mix(&p, &info).expect("encodable");
            assert_eq!(decode_mix(&f, &info), Some(p), "{p:?}");
        }
        let f = encode_mix(
            &Param::MixVol {
                bus: 0,
                ch: 19,
                gain: 1.0,
            },
            &info,
        )
        .expect("enc");
        assert_eq!(f.index, 32 + 19);
        assert_eq!(
            encode_mix(
                &Param::MixVol {
                    bus: 7,
                    ch: 0,
                    gain: 1.0
                },
                &info
            ),
            None
        );
        assert_eq!(
            encode_mix(
                &Param::MixVol {
                    bus: 0,
                    ch: 32,
                    gain: 1.0
                },
                &info
            ),
            None
        );
        assert_eq!(encode_mix(&Param::Mono { on: true }, &info), None);
    }

    #[test]
    fn mix_pan_mute_solo_and_clamping() {
        let info = identify(&mk5_dump()).expect("identified");
        assert_eq!(
            decode_mix(&fixed(P_MIX_PAN, 3, 0.5), &info),
            Some(Param::MixPan {
                bus: 0,
                ch: 3,
                value: 0.0
            })
        );
        assert_eq!(
            decode_mix(&fixed(P_MIX_FADER, 3, 9.0), &info),
            Some(Param::MixVol {
                bus: 0,
                ch: 3,
                gain: MIX_GAIN_MAX
            })
        );
        let b = |p, on: u8| Frame {
            prop_id: p,
            index: 4,
            value: Value::U8(on),
        };
        assert_eq!(
            decode_mix(&b(P_MIX_MUTE, 1), &info),
            Some(Param::MixMute {
                bus: 0,
                ch: 4,
                on: true
            })
        );
        assert_eq!(
            decode_mix(&b(P_MIX_SOLO, 0), &info),
            Some(Param::MixSolo {
                bus: 0,
                ch: 4,
                on: false
            })
        );
    }
}
