use std::fs;
use vs_link::{JoyFile, RouteFiles};
use vs_proto::{JoyLoad, JoyMap, Routes, Strip};

fn routes(bus: u8) -> Routes {
    let mut routes = Routes::default();
    routes.set(bus, Strip::Track(3), true);
    routes
}

#[test]
fn routing_files_keep_the_one_before() {
    let folder = std::env::temp_dir().join(format!("vs-files-{}", std::process::id()));
    let files = RouteFiles::at(folder.join("routing"));
    assert_eq!(files.names(), Ok(vec![]), "no folder yet");
    files.save("Live set", &routes(1), 16).unwrap();
    let path = files.save("Live set", &routes(2), 16).unwrap();
    files.save("Live set", &routes(3), 16).unwrap();
    files.save("drums", &routes(4), 16).unwrap();
    assert_eq!(files.names(), Ok(vec!["drums".into(), "Live set".into()]));
    assert_eq!(files.load("Live set"), Ok(routes(3)));
    assert_eq!(RouteFiles::read(&path.with_extension("bak")), Ok(routes(2)));
    assert_eq!(fs::read_dir(files.folder()).unwrap().count(), 3, "nothing else is left behind");

    // The computer stopped in the middle of an earlier save.
    fs::write(path.with_extension("bak.new"), "").unwrap();
    files.save("Live set", &routes(3), 16).unwrap();
    assert_eq!(fs::read_dir(files.folder()).unwrap().count(), 3);

    // Every routing from before a restore stays, but each only once.
    for (bus, name) in [(5, "Before restore 1"), (6, "Before restore 2"), (5, "Before restore 1")] {
        assert_eq!(files.save_before_restore(&routes(bus), 16).as_deref(), Ok(name));
        assert_eq!(files.load(name), Ok(routes(bus)));
    }

    for bad in ["", "..", ".hidden", "a/b", " a", "a\n", &"x".repeat(61)] {
        assert!(files.save(bad, &routes(1), 16).is_err(), "{bad:?}");
        assert!(files.load(bad).is_err(), "{bad:?}");
    }
    assert!(files.load("none").unwrap_err().contains("none.syx"));
    fs::write(&path, [0; 2000]).unwrap();
    assert!(files.load("Live set").unwrap_err().contains("not a"));

    // A folder that cannot be written loses nothing.
    let file = folder.join("file");
    fs::write(&file, "").unwrap();
    assert!(RouteFiles::at(file).save("x", &routes(1), 16).is_err());
    fs::remove_dir_all(&folder).unwrap();
}

/// Other programs write "Demo.Mid" and the like.
#[test]
fn a_song_is_found_whatever_the_case_of_its_ending() {
    let dir = std::env::temp_dir().join(format!("vs-song-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let song: vs_engine::Song = serde_json::from_str(r#"{"bars": 3, "bpm": 77, "events": []}"#).unwrap();
    std::fs::write(dir.join("Demo.Mid"), song.to_midi()).unwrap();
    let files = vs_link::SongFiles::at(dir.clone());
    assert_eq!(files.names().unwrap(), ["Demo"]);
    assert_eq!(files.load("Demo").unwrap().0.song, song);
    // Saved again, it stays one file.
    assert_eq!(files.save("Demo", &song, true).unwrap(), dir.join("Demo.Mid"));
    assert_eq!(files.names().unwrap(), ["Demo"]);
    assert!(dir.join("Demo.bak").exists() && !dir.join("Demo.mid").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

fn song(bars: u16, events: &[[u32; 4]]) -> vs_engine::Song {
    serde_json::from_value(serde_json::json!({ "bars": bars, "bpm": 100, "events": events })).unwrap()
}

/// The window and another program can save the same song at one moment.
#[test]
fn songs_saved_at_the_same_time_are_whole() {
    let dir = std::env::temp_dir().join(format!("vs-song-files-{}-together", std::process::id()));
    let songs: Vec<_> = (1..=4u16)
        .map(|n| song(n, &(0..2000).map(|i| [i / 21, 0x90, 60, u32::from(n)]).collect::<Vec<_>>()))
        .collect();
    std::thread::scope(|scope| {
        for song in &songs {
            let files = vs_link::SongFiles::at(dir.clone());
            scope.spawn(move || {
                for _ in 0..25 {
                    files.save("Same", song, true).unwrap();
                }
            });
        }
    });
    let files = vs_link::SongFiles::at(dir.clone());
    let whole = |path: std::path::PathBuf| {
        let saved = vs_link::SongFiles::read(&path).unwrap();
        assert!(saved.own && songs.contains(&saved.song), "{}", path.display());
    };
    whole(dir.join("Same.mid"));
    // The song and what was noted about it are from the same save.
    assert!(files.load("Same").unwrap().1);
    std::fs::rename(dir.join("Same.bak"), dir.join("Before.mid")).unwrap();
    whole(dir.join("Before.mid"));
    let mut left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, ["Before.mid", "Same.mid", "Same.moves"], "nothing half written is left");
    assert_eq!(files.names().unwrap(), ["Before", "Same"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A file from another program, or what a keyboard played, can hold
/// controllers that mean a fader here.
#[test]
fn a_song_keeps_that_it_leaves_the_mixer_alone() {
    let dir = std::env::temp_dir().join(format!("vs-song-files-{}-moves", std::process::id()));
    let files = vs_link::SongFiles::at(dir.clone());
    let moves = |name: &str| files.load(name).unwrap().1;
    let imported = song(2, &[[0, 0xB0, 7, 1]]);
    assert!(!files.holds("Import"));
    files.save("Import", &imported, false).unwrap();
    assert!(files.holds("Import") && !files.holds("Other"));
    let (opened, may) = files.load("Import").unwrap();
    assert!(opened.own, "the file is one of ours now");
    assert!(!may);
    assert_eq!(files.names().unwrap(), ["Import"]);
    // Saved again, the song from before is still the spare one.
    files.save("Import", &song(3, &[]), false).unwrap();
    assert_eq!(vs_link::SongFiles::read(&dir.join("Import.bak")).unwrap().song, imported);
    assert!(!moves("Import"));
    // The choice can be taken back, and it is the song's own.
    files.save("Other", &imported, true).unwrap();
    assert!(moves("Other"));
    files.save("Import", &imported, true).unwrap();
    assert!(moves("Import"));
    // Saved without it many times, nothing but the song, the one before and the note is left.
    for bars in 2..6 {
        files.save("Import", &song(bars, &[]), false).unwrap();
    }
    // What is noted has no spare file, also when the song is not there any more.
    fs::remove_file(dir.join("Other.mid")).unwrap();
    files.save("Other", &imported, true).unwrap();
    let mut left: Vec<_> =
        fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["Import.bak", "Import.mid", "Import.moves", "Other.mid", "Other.moves"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn what_a_song_may_do_to_the_mixer_belongs_to_that_very_file() {
    let dir = std::env::temp_dir().join(format!("vs-song-files-{}-bound", std::process::id()));
    let files = vs_link::SongFiles::at(dir.clone());
    let moves = |name: &str| files.load(name).unwrap().1;
    let (first, second) = (song(2, &[[0, 0xB0, 7, 1]]), song(2, &[[0, 0xB0, 7, 99]]));
    // The first was saved to leave the mixer alone, the second to move it.
    files.save("Take", &first, false).unwrap();
    files.save("Take", &second, true).unwrap();
    assert!(moves("Take"));
    // The first one comes back from the spare file. What was noted is about the second.
    fs::copy(dir.join("Take.bak"), dir.join("Take.mid")).unwrap();
    assert_eq!(
        files.load("Take").unwrap(),
        (vs_link::SongFiles::read(&dir.join("Take.bak")).unwrap(), false)
    );
    // The same when another program writes the file.
    files.save("Take", &second, true).unwrap();
    assert!(moves("Take"));
    fs::write(dir.join("Take.mid"), first.to_midi()).unwrap();
    assert!(!moves("Take"));

    // Without any note: ours from the Atari's disk may, another program's file may not.
    fs::write(dir.join("SONG1.MID"), first.to_midi()).unwrap();
    assert!(moves("SONG1"));
    let mut foreign = first.to_midi();
    foreign[13] = 96;
    fs::write(dir.join("Foreign.mid"), &foreign).unwrap();
    let (opened, may) = files.load("Foreign").unwrap();
    assert!(!opened.own && !may);
    // A note of the version before this one still counts.
    fs::write(dir.join("SONG1.nomoves"), "").unwrap();
    assert!(!moves("SONG1"));
    files.save("SONG1", &first, true).unwrap();
    assert!(moves("SONG1") && !dir.join("SONG1.nomoves").exists());

    // A note that cannot be written leaves the song as it was, and the mixer alone.
    files.save("Take", &first, true).unwrap();
    fs::remove_file(dir.join("Take.moves")).unwrap();
    fs::create_dir(dir.join("Take.moves")).unwrap();
    assert!(files.save("Take", &second, true).unwrap_err().contains("Take.moves"));
    assert_eq!(files.load("Take").map(|(opened, may)| (opened.song, may)), Ok((first.clone(), false)));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn mix_files_are_the_ataris_and_belong_to_one_recorder() {
    let mix = |first: u8| vs_proto::Mix {
        levels: std::array::from_fn(|i| first + 6 * i as u8),
        pans: std::array::from_fn(|i| 1 + 8 * i as u8),
    };
    let folder = std::env::temp_dir().join(format!("vs-mix-files-{}", std::process::id()));
    let files = vs_link::MixFiles::at(folder.join("mixes"));
    assert_eq!(files.names(), Ok(vec![]), "no folder yet");
    let path = files.save("Rough", &mix(20), 16).unwrap();
    files.save("Rough", &mix(21), 16).unwrap();
    assert_eq!(files.names(), Ok(vec!["Rough".into()]));
    assert_eq!(files.load("Rough", 16), Ok(mix(21)));
    assert_eq!(vs_link::MixFiles::read(&path.with_extension("bak"), 16), Ok(mix(20)));
    let other = files.load("Rough", 17).unwrap_err();
    assert!(
        other.contains("Rough.syx") && other.ends_with("saved from a recorder with Device ID 17."),
        "{other}"
    );

    // What the Atari wrote for the first of these, from the reference run.
    let atari = "F0 41 10 00 0E 12 02 06 20 14 1A 20 26 2C 32 38 3E 44 4A 50 56 5C 62 68 6E 48 F7 \
                 F0 41 10 00 0E 12 02 06 60 01 09 11 19 21 29 31 39 41 49 51 59 61 69 71 79 48 F7";
    let bytes: Vec<u8> = atari.split(' ').map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
    assert_eq!(fs::read(path.with_extension("bak")).unwrap(), bytes);
    let from_disk = folder.join("VSMIX.SYX");
    fs::write(&from_disk, &bytes).unwrap();
    assert_eq!(vs_link::MixFiles::read(&from_disk, 16), Ok(mix(20)));
    fs::write(&from_disk, [&bytes[..], &[0]].concat()).unwrap();
    assert!(vs_link::MixFiles::read(&from_disk, 16).unwrap_err().contains("55 bytes"));

    // Every mix from before a recall stays, but each only once.
    for (first, name) in [(5, "Before recall 1"), (6, "Before recall 2"), (5, "Before recall 1")] {
        assert_eq!(files.save_before_recall(&mix(first), 16).as_deref(), Ok(name));
        assert_eq!(files.load(name, 16), Ok(mix(first)));
    }
    assert!(files.load("none", 16).unwrap_err().contains("none.syx"));
    assert!(files.save("a/b", &mix(1), 16).is_err());
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_joystick_map_is_the_ataris_file_and_the_one_before_is_kept() {
    let folder = std::env::temp_dir().join(format!("vs-files-joy-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    let file = JoyFile::at(folder.join("joymap.cfg"));
    assert_eq!(file.load(), (JoyMap::STUDIO, JoyLoad::Preset), "no folder yet");
    let (mixer, locators) = (JoyMap::PRESETS[1].1, JoyMap::PRESETS[3].1);
    file.save(&mixer).unwrap();
    assert_eq!(fs::read(file.path()).unwrap(), b"[1,2,3,4,5,8]\r\n");
    assert_eq!(file.load(), (mixer, JoyLoad::Own));
    file.save(&locators).unwrap();
    assert_eq!(file.load(), (locators, JoyLoad::Own));
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 2, "the file and the one before");

    // The newer file is gone: the one kept at the last save is used.
    fs::remove_file(file.path()).unwrap();
    assert_eq!(file.load(), (mixer, JoyLoad::Recovered));
    // A file that is no map is not replaced by the older one, as on the Atari.
    fs::write(file.path(), "[1,2,3").unwrap();
    assert_eq!(file.load(), (JoyMap::STUDIO, JoyLoad::Unreadable));
    fs::write(file.path(), format!("[1,2,3,4,5,8]{}", " ".repeat(200))).unwrap();
    assert_eq!(file.load(), (JoyMap::STUDIO, JoyLoad::Unreadable), "longer than the Atari reads");
    // Something that cannot be read at all is no map either.
    fs::remove_file(file.path()).unwrap();
    fs::create_dir(file.path()).unwrap();
    assert_eq!(file.load(), (JoyMap::STUDIO, JoyLoad::Unreadable));
    fs::remove_dir_all(&folder).unwrap();
}

/// The Atari writes the names of its files in capitals.
#[test]
fn the_joystick_map_of_the_ataris_disk_is_read_and_replaced() {
    let folder = std::env::temp_dir().join(format!("vs-files-joy-atari-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    let [mixer, transport, locators] = [1, 2, 3].map(|i| JoyMap::PRESETS[i].1);
    fs::write(folder.join("JOYMAP.CFG"), mixer.encode()).unwrap();
    fs::write(folder.join("JOYMAP.BAK"), locators.encode()).unwrap();
    let file = JoyFile::at(folder.join("joymap.cfg"));
    assert_eq!(file.load(), (mixer, JoyLoad::Own));
    fs::rename(folder.join("JOYMAP.CFG"), folder.join("AWAY")).unwrap();
    assert_eq!(file.load(), (locators, JoyLoad::Recovered));
    fs::rename(folder.join("AWAY"), folder.join("JOYMAP.CFG")).unwrap();
    // A save replaces them: the Atari's map is the one kept, and nothing else stays.
    file.save(&transport).unwrap();
    let mut names: Vec<_> = fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, ["joymap.bak", "joymap.cfg"]);
    assert_eq!(file.load(), (transport, JoyLoad::Own));
    assert_eq!(fs::read(folder.join("joymap.bak")).unwrap(), mixer.encode());
    // This program's spelling counts where both are there.
    fs::write(folder.join("JOYMAP.CFG"), locators.encode()).unwrap();
    assert_eq!(file.load(), (transport, JoyLoad::Own));
    file.save(&mixer).unwrap();
    assert_eq!(file.load(), (mixer, JoyLoad::Own));
    assert_eq!(fs::read(folder.join("JOYMAP.CFG")).unwrap(), locators.encode());
    fs::remove_dir_all(&folder).unwrap();
}
