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
    assert_eq!(Strip::locate(Addr::new(2, 0, 0x10)), None, "V-Tracks are not a strip status");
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
    ];
    assert_eq!(groups.len(), Param::ALL.len());
    for (i, (param, (name, b, c))) in Param::ALL.into_iter().zip(groups).enumerate() {
        assert_eq!((param.index(), param.name()), (i, name));
        assert_eq!(name.replace('_', "-").parse(), Ok(param));
        let at = |strip: Strip| strip.address(param);
        assert_eq!(at(Strip::Track(0)), Some(Addr::new(2, b, c)), "{name}");
        assert_eq!(at(Strip::Track(15)), Some(Addr::new(2, b, c + 15)), "{name}");
        if param != Param::Status {
            assert_eq!(at(Strip::Input(0)), Some(Addr::new(2, b, c + 16)), "{name}");
            assert_eq!(at(Strip::Input(9)), Some(Addr::new(2, b, c + 25)), "{name}");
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
    assert_eq!("fx1_switch".parse::<Param>().unwrap().parse_value("post"), Ok(2));
}
