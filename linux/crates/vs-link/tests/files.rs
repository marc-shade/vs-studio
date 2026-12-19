use std::fs;
use vs_link::RouteFiles;
use vs_proto::{Routes, Strip};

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
    assert_eq!(files.load("Demo").unwrap().song, song);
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
    std::fs::rename(dir.join("Same.bak"), dir.join("Before.mid")).unwrap();
    whole(dir.join("Before.mid"));
    let mut left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, ["Before.mid", "Same.mid"], "nothing half written is left");
    assert_eq!(files.names().unwrap(), ["Before", "Same"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A file from another program, or what a keyboard played, can hold
/// controllers that mean a fader here.
#[test]
fn a_song_keeps_that_it_leaves_the_mixer_alone() {
    let dir = std::env::temp_dir().join(format!("vs-song-files-{}-moves", std::process::id()));
    let files = vs_link::SongFiles::at(dir.clone());
    let imported = song(2, &[[0, 0xB0, 7, 1]]);
    files.save("Import", &imported, false).unwrap();
    let opened = files.load("Import").unwrap();
    assert!(opened.own, "the file is one of ours now");
    assert!(!files.mixer_moves("Import", opened.own));
    assert_eq!(files.names().unwrap(), ["Import"]);
    // Saved again, the song from before is still the spare one.
    files.save("Import", &song(3, &[]), false).unwrap();
    assert_eq!(vs_link::SongFiles::read(&dir.join("Import.bak")).unwrap().song, imported);
    assert!(!files.mixer_moves("Import", true));
    // The choice can be taken back, and it is the song's own.
    files.save("Other", &imported, true).unwrap();
    assert!(files.mixer_moves("Other", true));
    files.save("Import", &imported, true).unwrap();
    assert!(files.mixer_moves("Import", true));
    // What another program wrote never moves the mixer by itself.
    assert!(!files.mixer_moves("Import", false));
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
