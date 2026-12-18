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
