use vs_proto::*;

fn hex(text: &str) -> Vec<u8> {
    text.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
}

fn parse(bytes: &[u8]) -> Vec<Incoming> {
    let mut parser = Parser::default();
    bytes.iter().filter_map(|b| parser.feed(*b)).collect()
}

// Both replies below were captured from Marc's VS-1680 on 2026-12-18.
#[test]
fn captured_identity_reply_is_a_vs1680() {
    let frame = hex("F0 7E 10 06 02 41 0E 01 00 00 00 00 02 02 F7");
    let Some(Reply::Identity(id)) = decode(0, &frame) else { panic!("not decoded") };
    assert!(id.is_vs1680());
    assert_eq!((id.device, id.version), (0x10, [0, 0, 2, 2]));
}

#[test]
fn captured_track_reply_is_sixteen_play_tracks_on_take_one() {
    let mut body = hex("02 00 00");
    body.extend([1u8; 16]);
    body.extend([0u8; 16]);
    let frame = hex("F0 41 10 00 0E 12 02 00 00 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 \
         00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 6E F7");
    assert_eq!(
        decode(0x10, &frame),
        Some(Reply::Data { addr: Addr::new(2, 0, 0), data: body[3..].to_vec() })
    );
}

#[test]
fn read_request_matches_the_one_the_recorder_answered() {
    assert_eq!(rq1(0x10, Addr::new(2, 0, 0), 32), hex("F0 41 10 00 0E 11 02 00 00 00 00 20 5E F7"));
}

#[test]
fn oversized_sysex_is_dropped_and_the_parser_recovers() {
    let mut bytes = vec![0xF0];
    bytes.resize(70_000, 1);
    bytes.extend([0xF7, 0xB0, 7, 100]);
    assert_eq!(parse(&bytes), [Incoming::Channel { status: 0xB0, a: 7, b: 100 }]);
}

#[test]
fn stray_data_and_a_lone_end_byte_are_ignored() {
    assert_eq!(parse(&[5, 6, 0xF7, 7, 0xF6, 8, 9]), []);
}

#[test]
fn song_position_and_program_change() {
    assert_eq!(
        parse(&[0xF2, 8, 1, 0xC3, 5]),
        [Incoming::SongPosition(136), Incoming::Channel { status: 0xC3, a: 5, b: 0 }]
    );
}

#[test]
fn timecode_assembles_forwards_and_backwards() {
    let pieces = [0x0E, 0x10, 0x23, 0x31, 0x41, 0x50, 0x61, 0x76];
    let want = Timecode::new(3, 1, 1, 19, 14);
    let mut mtc = Mtc::default();
    assert_eq!(pieces.iter().filter_map(|p| mtc.piece(*p)).next_back(), want);
    let mut mtc = Mtc::default();
    assert_eq!(pieces.iter().rev().filter_map(|p| mtc.piece(*p)).next_back(), want);
    let mut mtc = Mtc::default();
    assert_eq!(pieces[2..].iter().find_map(|p| mtc.piece(*p)), None, "a partial set");
}

#[test]
fn strips_and_registers_map_both_ways() {
    for strip in Strip::all() {
        for param in Param::ALL {
            if let Some(addr) = strip.address(param) {
                assert_eq!(Strip::locate(addr), Some((strip, param)), "{addr:?}");
            }
        }
        assert_eq!(strip.to_string().parse(), Ok(strip));
    }
    assert_eq!(Strip::Input(3).address(Param::Status), None);
    assert_eq!(Strip::Input(3).address(Param::Take), None);
    assert_eq!(Strip::locate(Addr::new(2, 0, 0x20)), None, "reserved");
    for bad in ["", "t", "t0", "t17", "i11", "x1", "é1"] {
        assert!(bad.parse::<Strip>().is_err(), "{bad}");
    }
}

// First register of each group in Roland's MIDI Implementation, pp. 24 to 29.
#[test]
fn every_setting_has_rolands_address() {
    let groups = [
        ("level", 6, 0x20),
        ("pan", 6, 0x60),
        ("status", 0, 0),
        ("mute", 15, 0x40),
        ("solo", 15, 0x20),
        ("phase", 0, 0x60),
        ("fader_group", 17, 0x40),
        ("eq_on", 1, 0x20),
        ("low_freq", 1, 0x40),
        ("low_gain", 1, 0x60),
        ("mid_freq", 2, 0),
        ("mid_gain", 2, 0x20),
        ("mid_q", 2, 0x40),
        ("high_freq", 2, 0x60),
        ("high_gain", 3, 0),
        ("fx1_switch", 11, 0x20),
        ("fx1_level", 11, 0x40),
        ("fx1_pan", 11, 0x60),
        ("fx2_switch", 12, 0),
        ("fx2_level", 12, 0x20),
        ("fx2_pan", 12, 0x40),
        ("fx3_switch", 12, 0x60),
        ("fx3_level", 13, 0),
        ("fx3_pan", 13, 0x20),
        ("fx4_switch", 13, 0x40),
        ("fx4_level", 13, 0x60),
        ("fx4_pan", 14, 0),
        ("aux_switch", 14, 0x20),
        ("aux_level", 14, 0x40),
        ("aux_pan", 14, 0x60),
        ("insert1_mode", 3, 0x20),
        ("insert1_send", 3, 0x40),
        ("insert1_return", 3, 0x60),
        ("insert2_mode", 4, 0),
        ("insert2_send", 4, 0x20),
        ("insert2_return", 4, 0x40),
        ("insert3_mode", 4, 0x60),
        ("insert3_send", 5, 0),
        ("insert3_return", 5, 0x20),
        ("insert4_mode", 5, 0x40),
        ("insert4_send", 5, 0x60),
        ("insert4_return", 6, 0),
        ("take", 0, 0x10),
        ("bus1", 7, 0x20),
        ("bus2", 7, 0x30),
        ("bus3", 7, 0x40),
        ("bus4", 7, 0x50),
        ("bus5", 7, 0x60),
        ("bus6", 7, 0x70),
        ("bus7", 8, 0),
        ("bus8", 8, 0x10),
        ("bus9", 8, 0x20),
        ("bus10", 8, 0x30),
        ("bus11", 8, 0x40),
        ("bus12", 8, 0x50),
        ("bus13", 8, 0x60),
        ("bus14", 8, 0x70),
        ("bus15", 9, 0),
        ("bus16", 9, 0x10),
        ("link", 15, 0x60),
    ];
    // Inputs follow 16 registers later, and 256 later for the busses.
    let inputs = |param: Param, b, c| match param {
        Param::Route(_) => Addr::new(2, b + 2, c),
        _ => Addr::new(2, b, c + 16),
    };
    assert_eq!(groups.len(), Param::ALL.len());
    for (i, (param, (name, b, c))) in Param::ALL.into_iter().zip(groups).enumerate() {
        assert_eq!((param.index(), param.name()), (i, name));
        assert_eq!(name.replace('_', "-").parse(), Ok(param));
        let at = |strip: Strip| strip.address(param);
        assert_eq!(at(Strip::Track(0)), Some(Addr::new(2, b, c)), "{name}");
        assert_eq!(at(Strip::Track(15)), Some(Addr::new(2, b, c + 15)), "{name}");
        if !matches!(param, Param::Status | Param::Take) {
            assert_eq!(at(Strip::Input(0)), Some(inputs(param, b, c)), "{name}");
            assert_eq!(at(Strip::Input(9)), Some(inputs(param, b, c).offset(9)), "{name}");
        }
        for strip in Strip::all() {
            if let Some((channel, cc)) = strip.cc(param) {
                assert_eq!(Strip::from_cc(channel, cc), Some((strip, param)));
            }
        }
    }
    assert!("bass".parse::<Param>().is_err());
}

#[test]
fn meter_codes_cover_silence_to_full_scale() {
    assert_eq!(meter_db(0), Some(f32::NEG_INFINITY));
    assert_eq!((meter_db(1), meter_db(54), meter_db(55)), (Some(-51.0), Some(0.0), None));
}

// Worked examples printed in Roland's MIDI Implementation beside 03 00 04:
// one minute is 180000 blocks at 48 kHz and 120000 at 32 kHz.
#[test]
fn positions_match_the_manual() {
    let at = |digits, register| Position {
        blocks: Position::blocks_from(&digits),
        sample_rate: Position::sample_rate(register).unwrap(),
    };
    assert_eq!(at([0, 0x0A, 0x7E, 0x20], 0).blocks, 180_000);
    assert_eq!(at([0, 0x0A, 0x7E, 0x20], 0).seconds(), 60.0);
    assert_eq!(at([0, 0x0A, 0x0B, 0x7F], 1).seconds(), 60.0);
    assert_eq!(at([0, 0x07, 0x29, 0x40], 2).seconds(), 60.0);
    assert_eq!(Position::sample_rate(3), None);
}

#[test]
fn values_read_back_as_they_are_written() {
    for param in Param::ALL {
        // A pan of 64 is written "0", and that could be meant as the number.
        for value in param.range().filter(|v| param.text(*v) != "0" || param.range().contains(&0)) {
            assert_eq!(param.parse_value(&param.text(value)), Ok(value), "{param} {}", param.text(value));
        }
    }
    let send = |text| "insert1_send".parse::<Param>().unwrap().parse_value(text);
    assert_eq!((send("-42"), send("0"), send("+6dB"), send("8").is_err()), (Ok(0), Ok(7), Ok(8), true));
    assert_eq!((Param::Take.parse_value("2"), Param::Take.parse_value("0").is_err()), (Ok(1), true));
    assert_eq!("fx1_switch".parse::<Param>().unwrap().parse_value("post"), Ok(2));
}

#[test]
fn a_damaged_routing_file_is_refused() {
    let mut routes = Routes::default();
    routes.set(2, Strip::Track(4), true);
    routes.set(15, Strip::Input(9), true);
    let file = routes.to_file(0x10);
    assert_eq!(file.len(), 16 * 27 + 16 * 21);
    assert_eq!(Routes::from_file(&file), Ok(routes));
    assert_eq!(Routes::from_file(&routes.to_file(0x05)), Ok(routes), "another Device ID");
    for cut in [0, 2, 3, 30, file.len() - 1] {
        assert_eq!(Routes::from_file(&file[..cut]), Err(FileError::Incomplete), "{cut}");
    }
    assert_eq!(Routes::from_file(&[&file[..], &[0]].concat()), Err(FileError::TooLong));
    // Any single damaged byte is found: address, switch, checksum, frame.
    for i in 0..file.len() {
        let mut bad = file.clone();
        bad[i] ^= 2;
        assert!(Routes::from_file(&bad).is_err(), "byte {i}");
    }
    let mut two = file.clone();
    two[9] = 2;
    two[25] = (two[25] + 126) & 127;
    assert_eq!(Routes::from_file(&two), Err(FileError::Damaged(Row::nth(0).unwrap())), "2 is no switch");
}

#[test]
fn the_effects_list_fits_the_registers() {
    let all = Algorithm::all();
    assert_eq!(all.len(), 36);
    assert_eq!(all.iter().map(|a| a.fields.len()).sum::<usize>(), 824);
    for (i, algorithm) in all.iter().enumerate() {
        assert_eq!(usize::from(algorithm.number), i);
        let mut end = HEADER_LEN;
        for field in &algorithm.fields {
            let name = format!("{}: {}", algorithm.name, field.name);
            assert!(field.address >= end && matches!(field.width, 1 | 2), "{name}");
            assert!(field.width == 1 || field.address % 2 == 0, "{name}");
            end = field.address + field.width;
            assert!(u16::from(end) <= UNIT_LEN, "{name}");
            assert!(field.low < field.high, "{name}");
            for value in [field.low, field.high, 0] {
                let pair = field.encode(value, [5, 9]);
                assert!(pair.iter().all(|b| *b < 128), "{name} {value}");
                assert!(!field.contains(value) || field.decode(pair) == value, "{name} {value}");
                if field.width == 1 {
                    let other = usize::from(1 - field.address % 2);
                    assert_eq!(pair[other], [5, 9][other], "{name} leaves its neighbour alone");
                }
            }
        }
    }
}

#[test]
fn settings_of_the_effect_units() {
    let at = |unit, param: UnitParam| param.address(unit);
    assert_eq!(at(Unit::Fx1, UnitParam::Return), Addr::new(2, 16, 0x3F));
    assert_eq!(at(Unit::Fx4, UnitParam::Return), Addr::new(2, 17, 1));
    assert_eq!(at(Unit::Fx1, UnitParam::Insert), Addr::new(2, 17, 0x16));
    assert_eq!(at(Unit::Fx4, UnitParam::InsertReturn), Addr::new(2, 17, 0x21));
    for unit in Unit::ALL {
        for param in UnitParam::ALL {
            assert_eq!(UnitParam::locate(param.address(unit)), Some((unit, param)));
        }
        assert_eq!(unit.to_string().parse(), Ok(unit));
        assert_eq!(Unit::locate(unit.addr().offset(20)), Some((unit, 20)));
    }
    assert!(Unit::Fx1.can_run(35) && !Unit::Fx2.can_run(35) && !Unit::Fx1.can_run(36));
    for number in [210, 299, 500] {
        assert_eq!(Unit::Fx1.patch(number), None);
    }
    assert_eq!(Unit::Fx3.patch(412), Some([vec![0xB2, 0, 0], vec![0xB2, 32, 4], vec![0xC2, 12]]));
}

#[test]
fn v_tracks_have_one_name_each() {
    let all: Vec<_> = (0..16).flat_map(|t| (0..16).map(move |v| VTrack::new(t, v).unwrap())).collect();
    for take in &all {
        assert_eq!(take.to_string().parse(), Ok(*take));
    }
    assert_eq!(all.iter().collect::<std::collections::BTreeSet<_>>().len(), 256);
    for bad in ["t0v1", "t17v1", "t1v17", "t1", "v1", "t1v", ""] {
        assert!(bad.parse::<VTrack>().is_err(), "{bad}");
    }
}

/// Answers of the real recorder, 2026-12-18.
#[test]
fn remote_answers_are_understood() {
    let take = |s: &str| s.parse::<VTrack>().unwrap();
    let name = [&[0x45, 0, 1], &b"V.T 1- 2        "[..]].concat();
    assert_eq!(
        RemoteReply::parse(&name),
        Some(RemoteReply::Name { take: take("t1v2"), name: "V.T 1- 2".into() })
    );
    let events = [0x48, 0, 0, 0, 0, 17, 0, 0, 24, 0, 0, 4];
    assert_eq!(RemoteReply::parse(&events), Some(RemoteReply::Events { take: take("t1v1"), count: 4 }));
    let none = [0x48, 1, 96, 3, 127, 127, 3, 127, 127, 0, 0, 0];
    assert_eq!(RemoteReply::parse(&none), Some(RemoteReply::Events { take: take("t15v1"), count: 0 }));
    assert_eq!(RemoteReply::parse(&[0x40]), Some(RemoteReply::Complete));
    assert_eq!(RemoteReply::parse(&[0x41, 5]), Some(RemoteReply::Error(5)));
    for bad in [&[][..], &[0x45, 0, 0], &[0x43, 0, 0, 0, 0], &[0x48, 2, 0, 0, 0, 17, 0, 0, 24, 0, 0, 4]] {
        assert_eq!(RemoteReply::parse(bad), None, "{bad:?}");
    }
}

#[test]
fn times_are_written_and_read_in_one_way() {
    use vs_proto::{MAX_BLOCK, parse_time, time_text};
    for (blocks, text) in
        [(0, "0:00.000"), (2000, "0:00.726"), (165_375, "1:00.000"), (9_922_500, "1:00:00.000")]
    {
        assert_eq!(time_text(blocks, 44_100), text);
    }
    // A millisecond is more than two blocks, so a text is at most one off.
    for blocks in (0..MAX_BLOCK).step_by(1_234_567) {
        for rate in [32_000, 44_100, 48_000] {
            let back = parse_time(&time_text(blocks, rate), rate).unwrap();
            assert!(back.abs_diff(blocks) <= 2, "{blocks} at {rate}: {back}");
        }
    }
    for (text, blocks) in [
        ("12.5", Some(37_500)),
        (" 0:12.5 ", Some(37_500)),
        ("1:00:00", Some(10_800_000)),
        ("2000b", Some(2000)),
        ("268435455b", Some(MAX_BLOCK)),
        ("268435456b", None),
        ("99:00:00", None),
        ("", None),
        ("1:", None),
        (":1", None),
        ("-1", None),
        ("+5b", None),
        ("1.5:00", None),
        ("1:1:1:1", None),
        ("1e3", None),
        ("inf", None),
        (".", None),
    ] {
        assert_eq!(parse_time(text, 48_000), blocks, "{text:?}");
    }
}

#[test]
fn the_midi_settings_are_where_the_atari_reads_them() {
    let covered: Vec<Addr> =
        Setup::READS.iter().flat_map(|(start, n)| (0..*n).map(|i| start.offset(i))).collect();
    let fields: Vec<Addr> = Setup::ALL.iter().map(|field| field.addr()).collect();
    assert_eq!(covered, [fields[..5].to_vec(), vec![fields[5], fields[6]]].concat());
    assert_eq!(Setup::ALL.map(Setup::maximum), [31, 1, 1, 1, 2, 2, 3]);
    assert_eq!(Setup::locate(Addr::new(0, 6, 0x4A)), Some(Setup::Mmc));
    assert_eq!(Setup::locate(Addr::new(0, 0, 0x17)), None);
    assert_eq!(Setup::DeviceId.text(16), "17");
    assert_eq!(Setup::Thru.text(1), "Thru");
    assert_eq!(Setup::SysexTx.text(0), "Off");
    assert_eq!(Setup::MixerControl.text(1), "C.C.");
    assert_eq!(Setup::Mmc.text(2), "Slave");
    assert_eq!(Setup::Sync.text(2), "MIDIclk");
    assert_eq!((SyncGen::Mtc as u8, SyncGen::Clock as u8), (1, 2));
}

#[test]
fn titles_and_song_counts_are_only_what_the_recorder_can_hold() {
    assert_eq!(title_bytes("Scratch"), Some(*b"Scratch     "));
    assert_eq!(title_bytes("Twelve chars"), Some(*b"Twelve chars"));
    assert_eq!(title_bytes(" a~"), Some(*b" a~         "));
    for bad in ["", "   ", "Thirteen char", "T\u{e4}st", "Tab\there", "Del\u{7f}"] {
        assert_eq!(title_bytes(bad), None, "{bad:?}");
    }
    assert_eq!(song_count([0, 1]), Some(1));
    assert_eq!(song_count([1, 72]), Some(200));
    assert_eq!(song_count([0, 0]), None);
    assert_eq!(song_count([1, 73]), None);
}

#[test]
fn a_mix_file_is_two_messages_and_only_a_whole_one_is_read() {
    let mix = Mix {
        levels: std::array::from_fn(|i| 100 + i as u8),
        pans: std::array::from_fn(|i| 1 + 8 * i as u8),
    };
    let file = mix.encode(0x10);
    assert_eq!(file.len(), Mix::FILE_LEN);
    assert_eq!(file[..9], hex("F0 41 10 00 0E 12 02 06 20"));
    assert_eq!(file[27..36], hex("F0 41 10 00 0E 12 02 06 60"));
    assert_eq!(file[9..25], mix.levels);
    assert_eq!(file[36..52], mix.pans);
    assert_eq!(mix.messages(0x10).concat(), file);
    assert_eq!(Mix::decode(&file, 0x10), Ok(mix));

    assert_eq!(Mix::decode(&file, 0x11), Err(MixError::OtherDevice(0x10)));
    assert_eq!(Mix::decode(&file[..53], 0x10), Err(MixError::Length(53)));
    assert_eq!(Mix::decode(&[&file[..], &[0]].concat(), 0x10), Err(MixError::Length(55)));
    let changed = |at: usize, value: u8| {
        let mut file = file.clone();
        file[at] = value;
        Mix::decode(&file, 0x10)
    };
    // A value without its checksum, a checksum, the end, an address, the second device.
    for (at, value) in [(9, 5), (25, 0), (26, 0xF0), (53, 0), (8, 0x21), (35, 0x21), (29, 0x11), (5, 0x11)] {
        assert_eq!(changed(at, value), Err(MixError::Damaged), "byte {at}");
    }
    assert_eq!(changed(12, 0x80), Err(MixError::Value));
    // A pan of 0 with a checksum that fits is still none.
    let none = Mix { pans: [0; 16], ..mix };
    assert!(!none.is_valid());
    assert_eq!(Mix::decode(&none.encode(0x10), 0x10), Err(MixError::Value));
    assert!(Mix { levels: [0; 16], pans: [127; 16] }.is_valid());
    assert!(!Mix { levels: [128; 16], ..mix }.is_valid());
}
