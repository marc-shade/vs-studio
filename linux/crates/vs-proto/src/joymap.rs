//! What the five inputs of a joystick do: the Atari's `JOYMAP.CFG`, which
//! both programs read and write.

/// What an input does. The numbers are those of the file and stay as they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    Off,
    /// What the direction means on the page that is shown.
    PageDirection,
    LevelUp,
    LevelDown,
    PanLeft,
    PanRight,
    PrevStrip,
    NextStrip,
    /// Stop while something runs, play otherwise.
    TogglePlay,
    Play,
    Stop,
    Rewind,
    Forward,
    Zero,
    /// Asks before it records.
    Record,
    PunchOut,
    /// Go to one of the recorder's locators, counted from 0.
    Locator(u8),
}

impl Action {
    pub const COUNT: u8 = 24;
    const LOCATORS: u8 = 16;
    const PLAIN: [Self; 16] = [
        Self::Off,
        Self::PageDirection,
        Self::LevelUp,
        Self::LevelDown,
        Self::PanLeft,
        Self::PanRight,
        Self::PrevStrip,
        Self::NextStrip,
        Self::TogglePlay,
        Self::Play,
        Self::Stop,
        Self::Rewind,
        Self::Forward,
        Self::Zero,
        Self::Record,
        Self::PunchOut,
    ];

    /// All of them, in the order of their numbers.
    pub fn all() -> impl Iterator<Item = Self> {
        (0..Self::COUNT).filter_map(Self::from_number)
    }

    pub fn from_number(number: u8) -> Option<Self> {
        match number {
            ..Self::LOCATORS => Some(Self::PLAIN[usize::from(number)]),
            Self::LOCATORS..Self::COUNT => Some(Self::Locator(number - Self::LOCATORS)),
            _ => None,
        }
    }

    pub fn number(self) -> u8 {
        match self {
            Self::Locator(slot) => Self::LOCATORS + slot,
            plain => Self::PLAIN.iter().position(|action| *action == plain).expect("all are listed") as u8,
        }
    }

    /// As the Atari names it.
    pub fn name(self) -> String {
        const NAMES: [&str; 16] = [
            "Off",
            "Page direction",
            "Fader +1",
            "Fader -1",
            "Pan left",
            "Pan right",
            "Previous strip",
            "Next strip",
            "Play / Stop",
            "Play",
            "Stop",
            "Rewind",
            "Fast forward",
            "Zero",
            "Record (confirm)",
            "Punch out",
        ];
        match self {
            Self::Locator(slot) => format!("Locator {}", slot + 1),
            plain => NAMES[usize::from(plain.number())].into(),
        }
    }
}

/// What a joystick has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Input {
    Up,
    Down,
    Left,
    Right,
    Fire,
}

impl Input {
    /// In the order of the file.
    pub const ALL: [Self; 5] = [Self::Up, Self::Down, Self::Left, Self::Right, Self::Fire];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Up => "Up",
            Self::Down => "Down",
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Fire => "Fire",
        }
    }
}

/// Where a map came from when the program started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoyLoad {
    /// From its file.
    Own,
    /// There is no file: the Studio preset.
    Preset,
    /// From the file kept at the last save, because the newer one is gone.
    Recovered,
    /// The file is none of a map: the Studio preset.
    Unreadable,
}

/// The action of each input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JoyMap([Action; 5]);

impl Default for JoyMap {
    fn default() -> Self {
        Self::STUDIO
    }
}

impl JoyMap {
    /// Directions as the page takes them, and Fire plays or stops.
    pub const STUDIO: Self = Self([
        Action::PageDirection,
        Action::PageDirection,
        Action::PageDirection,
        Action::PageDirection,
        Action::TogglePlay,
    ]);
    pub const PRESETS: [(&'static str, Self); 4] = [
        ("Studio", Self::STUDIO),
        (
            "Mixer",
            Self([Action::LevelUp, Action::LevelDown, Action::PanLeft, Action::PanRight, Action::TogglePlay]),
        ),
        (
            "Transport",
            Self([Action::Play, Action::Stop, Action::Rewind, Action::Forward, Action::TogglePlay]),
        ),
        (
            "Locators",
            Self([
                Action::Locator(0),
                Action::Locator(1),
                Action::Locator(2),
                Action::Locator(3),
                Action::Stop,
            ]),
        ),
    ];
    /// The Atari reads no longer file.
    pub const LONGEST: usize = 95;
    const VERSION: u8 = 1;

    pub fn get(&self, input: Input) -> Action {
        self.0[input as usize]
    }

    /// False for what no map has: Fire has no direction, and a locator is one of 8.
    pub fn set(&mut self, input: Input, action: Action) -> bool {
        let possible = match action {
            Action::PageDirection => input != Input::Fire,
            Action::Locator(slot) => slot < Action::COUNT - Action::LOCATORS,
            _ => true,
        };
        if possible {
            self.0[input as usize] = action;
        }
        possible
    }

    /// The file: a version and the five numbers, as `[1,1,1,1,1,8]`.
    pub fn encode(&self) -> Vec<u8> {
        let numbers: Vec<_> = self.0.iter().map(|action| action.number().to_string()).collect();
        format!("[{},{}]\r\n", Self::VERSION, numbers.join(",")).into_bytes()
    }

    /// Reads what the Atari reads, and nothing else: numbers of one or two
    /// digits without a leading zero, with blanks and line ends around them.
    pub fn decode(text: &[u8]) -> Option<Self> {
        if text.is_empty() || text.len() > Self::LONGEST {
            return None;
        }
        let blank = |byte: &u8| matches!(byte, b' ' | b'\t' | b'\r' | b'\n');
        let mut rest = text.iter().copied().skip_while(|byte| blank(byte)).peekable();
        let skip = |rest: &mut std::iter::Peekable<_>| while rest.next_if(|byte| blank(byte)).is_some() {};
        if rest.next() != Some(b'[') {
            return None;
        }
        let mut map = Self::STUDIO;
        for place in 0..=Input::ALL.len() {
            skip(&mut rest);
            let first = rest.next().filter(u8::is_ascii_digit)? - b'0';
            let second = rest.next_if(|byte| first != 0 && byte.is_ascii_digit()).map(|byte| byte - b'0');
            let number = second.map_or(first, |second| first * 10 + second);
            let fits = match place.checked_sub(1).map(|i| Input::ALL[i]) {
                None => number == Self::VERSION,
                Some(input) => map.set(input, Action::from_number(number)?),
            };
            if !fits {
                return None;
            }
            skip(&mut rest);
            let closes = place == Input::ALL.len();
            if rest.next() != Some(if closes { b']' } else { b',' }) {
                return None;
            }
        }
        skip(&mut rest);
        rest.next().is_none().then_some(map)
    }

    /// The map to start with, from the file and the one kept at the last save.
    /// A file that is no map is not replaced by the older one.
    pub fn load(file: Option<&[u8]>, kept: Option<&[u8]>) -> (Self, JoyLoad) {
        let (text, found) = match (file, kept) {
            (Some(text), _) => (text, JoyLoad::Own),
            (None, Some(text)) => (text, JoyLoad::Recovered),
            (None, None) => return (Self::STUDIO, JoyLoad::Preset),
        };
        Self::decode(text).map_or((Self::STUDIO, JoyLoad::Unreadable), |map| (map, found))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_has_its_number_and_its_name() {
        let all: Vec<_> = Action::all().collect();
        assert_eq!(all.len(), 24);
        for (number, action) in (0..).zip(&all) {
            assert_eq!((action.number(), Action::from_number(number)), (number, Some(*action)));
        }
        assert_eq!(Action::from_number(24), None);
        let name = |number| Action::from_number(number).unwrap().name();
        assert_eq!(
            [name(0), name(1), name(2), name(8)],
            ["Off", "Page direction", "Fader +1", "Play / Stop"]
        );
        assert_eq!(
            [name(14), name(15), name(16), name(23)],
            ["Record (confirm)", "Punch out", "Locator 1", "Locator 8"]
        );
        assert_eq!((Action::Record.number(), Action::Locator(3).number()), (14, 19));
    }

    #[test]
    fn the_presets_are_the_ataris() {
        let files =
            ["[1,1,1,1,1,8]\r\n", "[1,2,3,4,5,8]\r\n", "[1,9,10,11,12,8]\r\n", "[1,16,17,18,19,10]\r\n"];
        let names = ["Studio", "Mixer", "Transport", "Locators"];
        for ((name, map), (wanted, file)) in JoyMap::PRESETS.into_iter().zip(names.into_iter().zip(files)) {
            assert_eq!((name, map.encode()), (wanted, file.as_bytes().to_vec()));
            assert_eq!(JoyMap::decode(file.as_bytes()), Some(map));
        }
        assert_eq!(JoyMap::default(), JoyMap::STUDIO);
    }

    #[test]
    fn a_map_is_read_as_the_atari_reads_it() {
        let read = |text: &str| JoyMap::decode(text.as_bytes());
        let map = read(" \t[ 1 ,\r\n23, 0,7 ,14,\t15 ]\r\n \n").unwrap();
        let actions = [Action::Locator(7), Action::Off, Action::NextStrip, Action::Record, Action::PunchOut];
        assert_eq!(Input::ALL.map(|input| map.get(input)), actions);
        assert_eq!(map.encode(), b"[1,23,0,7,14,15]\r\n");
        for bad in [
            "",
            "[1,1,1,1,1,1]",   // Fire has no direction
            "[2,1,1,1,1,8]",   // another version
            "[1,24,1,1,1,8]",  // no such action
            "[1,01,1,1,1,8]",  // a leading zero
            "[1,100,1,1,1,8]", // three digits
            "[1,1,1,1,8]",     // an input is missing
            "[1,1,1,1,1,8,0]", // one too many
            "[1,1,1,1,1,8",    // not closed
            "1,1,1,1,1,8]",
            "[1,1,1,1,1,8]x",
            "[1,1,1,1,1,-8]",
            "[1, 1 1,1,1,8]",
            "[10,1,1,1,1,8]",
        ] {
            assert_eq!(read(bad), None, "{bad:?}");
        }
        let long = format!("[1,1,1,1,1,8]{}", " ".repeat(83));
        assert_eq!((long.len(), read(&long)), (96, None));
        assert_eq!(read(&long[..95]), Some(JoyMap::STUDIO));
    }

    #[test]
    fn fire_gets_no_direction_and_no_locator_is_a_ninth() {
        let mut map = JoyMap::PRESETS[1].1;
        assert!(!map.set(Input::Fire, Action::PageDirection) && !map.set(Input::Up, Action::Locator(8)));
        assert_eq!(map, JoyMap::PRESETS[1].1);
        assert!(map.set(Input::Up, Action::PageDirection) && map.set(Input::Fire, Action::Locator(7)));
        assert_eq!(map.encode(), b"[1,1,3,4,5,23]\r\n");
    }

    #[test]
    fn the_map_to_start_with_is_the_files_or_the_one_kept() {
        let (mixer, other) = (JoyMap::PRESETS[1].1, JoyMap::PRESETS[2].1);
        let (file, kept) = (mixer.encode(), other.encode());
        assert_eq!(JoyMap::load(Some(&file), Some(&kept)), (mixer, JoyLoad::Own));
        assert_eq!(JoyMap::load(None, Some(&kept)), (other, JoyLoad::Recovered));
        assert_eq!(JoyMap::load(None, None), (JoyMap::STUDIO, JoyLoad::Preset));
        assert_eq!(JoyMap::load(Some(b"[1,"), Some(&kept)), (JoyMap::STUDIO, JoyLoad::Unreadable));
        assert_eq!(JoyMap::load(None, Some(b"")), (JoyMap::STUDIO, JoyLoad::Unreadable));
    }
}
