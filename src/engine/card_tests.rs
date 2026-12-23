use super::*;
use crate::presets::test_dir;
use crate::state::{ClockSource, SampleRate, PREAMP_GAIN_MAX_DB};

struct Rig {
    engine: EngineHandle,
    link: DeviceLink,
    events: broadcast::Receiver<Envelope>,
    dir: PathBuf,
}

async fn rig(tag: &str) -> Rig {
    let dir = test_dir("card", tag);
    let (engine, link, _task) = start(EngineConfig::for_dir(Topology::default(), &dir)).await;
    let events = engine.subscribe();
    Rig {
        engine,
        link,
        events,
        dir,
    }
}

impl Rig {
    async fn next(&mut self) -> Envelope {
        tokio::time::timeout(Duration::from_secs(2), self.events.recv())
            .await
            .unwrap()
            .unwrap()
    }

    async fn snapshot(&mut self) -> (MotuState, SessionInfo) {
        loop {
            match self.next().await.event {
                ServerEvent::Snapshot { state, session } => return (*state, session),
                ServerEvent::Error { message } => panic!("{message}"),
                _ => {}
            }
        }
    }

    async fn connect(&mut self, dump: Vec<Param>) -> (MotuState, SessionInfo) {
        let info = DeviceInfo {
            topology: Topology::default(),
            ..DeviceInfo::default()
        };
        self.link
            .events
            .send(DeviceEvent::Identified(info))
            .await
            .unwrap();
        self.link
            .events
            .send(DeviceEvent::Synced(dump))
            .await
            .unwrap();
        self.snapshot().await
    }

    async fn run(&self, command: Command) {
        self.engine.command(Origin::Web(1), command).await.unwrap();
    }

    async fn live(&self) -> (MotuState, SessionInfo) {
        let events = self.engine.initial_events().await.unwrap();
        let ServerEvent::Snapshot { state, session } = events[0].clone() else {
            panic!("snapshot")
        };
        (*state, session)
    }

    async fn store(&self, name: &str, state: &MotuState) {
        PresetStore::new(self.dir.join("presets"))
            .save(name, state)
            .await
            .unwrap();
    }

    fn sent(&mut self) -> Vec<Param> {
        std::iter::from_fn(|| self.link.commands.try_recv().ok()).collect()
    }

    async fn close(self) {
        let _ = tokio::fs::remove_dir_all(self.dir).await;
    }
}

fn card_dump() -> Vec<Param> {
    vec![
        Param::CompThreshold { ch: 0, db: -30.0 },
        Param::CompRatio { ch: 0, ratio: 3.0 },
        Param::GateThreshold { ch: 1, db: -50.0 },
        Param::ReverbDecay { value: 40.0 },
        Param::SampleRate {
            rate: SampleRate::Hz96000,
        },
        Param::ClockSource {
            source: ClockSource::Optical,
        },
    ]
}

fn foreign_preset() -> MotuState {
    let mut s = MotuState::new(Topology::default());
    s.compressors[0].threshold_db = -5.0;
    s.compressors[0].ratio = 10.0;
    s.gates[1].threshold_db = -10.0;
    s.reverb.decay = 90.0;
    s.clock.sample_rate = SampleRate::Hz44100;
    s.clock.source = ClockSource::Spdif;
    s.control_room.dim = true;
    s.control_room.speaker_b = true;
    s.routing.matrix[0][0] = true;
    s.control_room.mono = true;
    s.input_eq[0][1].gain_db = 6.0;
    s
}

#[tokio::test]
async fn recall_on_a_card_keeps_what_it_cannot_write() {
    let mut r = rig("recall").await;
    let (card, _) = r.connect(card_dump()).await;
    r.store("p", &foreign_preset()).await;
    r.run(Command::LoadPreset { name: "p".into() }).await;
    let (state, session) = r.snapshot().await;
    assert_eq!(state.compressors, card.compressors);
    assert_eq!(state.gates, card.gates);
    assert_eq!(state.reverb, card.reverb);
    assert_eq!(state.clock.sample_rate, SampleRate::Hz96000);
    assert_eq!(state.clock.source, ClockSource::Optical);
    assert!(!state.control_room.dim);
    assert!(!state.control_room.speaker_b);
    assert!(!state.routing.matrix[0][0]);
    assert!(state.control_room.mono);
    assert_eq!(state.input_eq[0][1].gain_db, 6.0);
    assert!(!session.modified);
    let sent = r.sent();
    assert_eq!(
        sent,
        vec![
            Param::InputEqGain {
                ch: 0,
                band: 1,
                db: 6.0
            },
            Param::Mono { on: true },
        ]
    );
    r.close().await;
}

#[tokio::test]
async fn modified_flag_ignores_what_a_recall_cannot_restore() {
    let mut r = rig("modified").await;
    r.connect(card_dump()).await;
    r.store("p", &foreign_preset()).await;
    r.run(Command::LoadPreset { name: "p".into() }).await;
    r.snapshot().await;
    r.link
        .events
        .send(DeviceEvent::Changed(vec![Param::CompThreshold {
            ch: 0,
            db: -12.0,
        }]))
        .await
        .unwrap();
    assert!(matches!(r.next().await.event, ServerEvent::Changed { .. }));
    assert!(!r.live().await.1.modified);
    r.run(Command::Set(Param::Mono { on: false })).await;
    assert!(matches!(r.next().await.event, ServerEvent::Changed { .. }));
    assert!(r.live().await.1.modified);
    r.close().await;
}

#[tokio::test]
async fn demo_recall_simulates_everything() {
    let mut r = rig("demo").await;
    r.store("p", &foreign_preset()).await;
    r.run(Command::LoadPreset { name: "p".into() }).await;
    let (state, _) = r.snapshot().await;
    assert_eq!(state, foreign_preset());
    r.run(Command::Set(Param::Dim { on: false })).await;
    assert_eq!(
        r.next().await.event,
        ServerEvent::Changed {
            params: vec![Param::Dim { on: false }]
        }
    );
    r.close().await;
}

#[tokio::test]
async fn card_refuses_writes_it_cannot_carry_out() {
    let mut r = rig("refuse").await;
    r.connect(card_dump()).await;
    r.sent();
    let before = r.live().await.0;
    for param in [
        Param::Dim { on: true },
        Param::SpeakerB { on: true },
        Param::Route {
            input: 0,
            output: 0,
            on: true,
        },
        Param::CompThreshold { ch: 0, db: -3.0 },
        Param::GateBypass { ch: 0, on: true },
        Param::ReverbDecay { value: 1.0 },
        Param::SampleRate {
            rate: SampleRate::Hz48000,
        },
        Param::ClockSource {
            source: ClockSource::Internal,
        },
    ] {
        r.run(Command::Set(param)).await;
        let env = r.next().await;
        let ServerEvent::Error { message } = env.event else {
            panic!("{param:?} gave {:?}", env.event)
        };
        assert!(message.contains("cannot be written"), "{message}");
        assert_eq!(env.target, Target::Only(Origin::Web(1)));
    }
    assert!(r
        .engine
        .api_command(Command::Set(Param::Dim { on: true }))
        .await
        .unwrap()
        .is_err());
    assert_eq!(r.live().await.0, before);
    assert_eq!(r.sent(), Vec::new());
    r.close().await;
}

#[tokio::test]
async fn identifying_a_card_drops_values_only_demo_could_set() {
    let mut r = rig("leftover").await;
    for param in [
        Param::Dim { on: true },
        Param::SpeakerB { on: true },
        Param::Route {
            input: 0,
            output: 0,
            on: true,
        },
        Param::Mono { on: true },
    ] {
        r.run(Command::Set(param)).await;
        r.next().await;
    }
    let (state, _) = r.connect(Vec::new()).await;
    assert!(!state.control_room.dim);
    assert!(!state.control_room.speaker_b);
    assert!(!state.routing.matrix[0][0]);
    assert!(state.control_room.mono);
    r.close().await;
}

#[tokio::test]
async fn session_lists_what_the_server_can_write() {
    let r = rig("writable").await;
    let mut listed = r.live().await.1.writable;
    listed.sort();
    let mut expected = vec![
        "preamp_gain",
        "phase",
        "pad",
        "phantom",
        "main_vol",
        "phones_vol",
        "output_trim",
        "mono",
        "talkback",
        "mix_vol",
        "mix_pan",
        "mix_mute",
        "mix_solo",
        "optical_mode",
        "input_eq_mode",
        "input_eq_bypass",
        "input_eq_freq",
        "input_eq_gain",
        "input_eq_bw",
        "output_eq_mode",
        "output_eq_bypass",
        "output_eq_freq",
        "output_eq_gain",
        "output_eq_bw",
    ];
    expected.sort_unstable();
    assert_eq!(listed, expected);
    r.close().await;
}

#[tokio::test]
async fn recall_clamps_a_hand_edited_preset() {
    let mut r = rig("clamp").await;
    let mut wild = MotuState::new(Topology::default());
    wild.mixes[0].channels[0].gain = 99.0;
    wild.mixes[0].channels[0].pan = -9.0;
    wild.preamps[0].gain_db = 500.0;
    wild.compressors[0].ratio = 999.0;
    r.store("wild", &wild).await;
    r.run(Command::LoadPreset {
        name: "wild".into(),
    })
    .await;
    let (state, _) = r.snapshot().await;
    assert_eq!(state.mixes[0].channels[0].gain, crate::state::MIX_GAIN_MAX);
    assert_eq!(state.mixes[0].channels[0].pan, -1.0);
    assert_eq!(state.preamps[0].gain_db, PREAMP_GAIN_MAX_DB);
    assert_eq!(state.compressors[0].ratio, 100.0);
    assert!(r.sent().contains(&Param::PreampGain {
        ch: 0,
        db: PREAMP_GAIN_MAX_DB
    }));
    r.close().await;
}

#[tokio::test]
async fn a_preset_for_another_topology_is_refused() {
    let mut r = rig("topology").await;
    let other = MotuState::new(Topology {
        mixes: 2,
        ..Topology::default()
    });
    r.store("other", &other).await;
    let before = r.live().await.0;
    let import = Command::ImportPreset {
        name: "imported".into(),
        text: serde_json::json!({ "schema_version": 2, "name": "x", "state": other }).to_string(),
    };
    for command in [
        Command::LoadPreset {
            name: "other".into(),
        },
        import,
    ] {
        r.run(command).await;
        let event = r.next().await.event;
        let ServerEvent::Error { message } = event else {
            panic!("{event:?}")
        };
        assert!(message.contains("different topology"), "{message}");
    }
    assert_eq!(r.live().await.0, before);
    assert_eq!(r.sent(), Vec::new());
    assert!(!r.dir.join("presets").join("imported.json").exists());
    r.close().await;
}
