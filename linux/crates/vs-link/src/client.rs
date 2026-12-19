use crate::{Desk, LinkError, PATIENCE, Question, Request, Response, SOCKET, SendError, runtime_dir};
use std::{
    io::{self, BufRead, BufReader, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    thread,
};
use vs_engine::{Command, Engine, Song, State};

/// Uses the recorder through a [`Link`](crate::Link) in another program.
pub struct Client {
    commands: Mutex<BufReader<UnixStream>>,
    state: Arc<Mutex<Arc<State>>>,
    watcher: UnixStream,
}

impl Drop for Client {
    fn drop(&mut self) {
        // Ends the watching thread. The other side may already be closed.
        let _ = self.watcher.shutdown(Shutdown::Both);
    }
}

fn ask(stream: &mut BufReader<UnixStream>, request: &Request) -> io::Result<Response> {
    let mut line = serde_json::to_vec(request)?;
    line.push(b'\n');
    stream.get_mut().write_all(&line)?;
    receive(stream)
}

fn receive(stream: &mut BufReader<UnixStream>) -> io::Result<Response> {
    let mut line = String::new();
    if stream.read_line(&mut line)? == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(serde_json::from_str(&line)?)
}

/// A state as text has only the size of its song.
fn with_song(mut state: State, song: &Arc<Song>) -> State {
    state.session.song = song.clone();
    state
}

impl Client {
    /// `None` when no program is connected to the recorder.
    pub fn connect(
        dir: Option<&Path>,
        on_change: Option<Box<dyn Fn() + Send>>,
    ) -> Result<Option<Self>, LinkError> {
        let path = dir.map_or_else(runtime_dir, |d| Ok(d.into()))?.join(SOCKET);
        let open = || {
            let stream = UnixStream::connect(&path)?;
            stream.set_read_timeout(Some(PATIENCE))?;
            stream.set_write_timeout(Some(PATIENCE))?;
            io::Result::Ok(BufReader::new(stream))
        };
        let failed = |e| LinkError::Io(path.clone(), e);
        let mut watcher = match open() {
            Ok(stream) => stream,
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => {
                return Ok(None);
            }
            Err(e) => return Err(failed(e)),
        };
        let commands = open().map_err(failed)?;
        // The song comes before the first state that has only its size.
        let mut song = Arc::default();
        let mut answer = ask(&mut watcher, &Request::Ask { ask: Question::Watch }).map_err(failed)?;
        if let Response::Song(first) = answer {
            song = first;
            answer = receive(&mut watcher).map_err(failed)?;
        }
        let first = match answer {
            Response::State(state) => with_song(*state, &song),
            Response::Error(why) => return Err(LinkError::Turned(why)),
            other => return Err(LinkError::Turned(format!("unexpected answer {other:?}"))),
        };
        let closer = watcher.get_ref().try_clone().map_err(failed)?;
        let state = Arc::new(Mutex::new(Arc::new(first)));
        let shown = state.clone();
        thread::Builder::new()
            .name("vs-watch".into())
            .spawn(move || {
                loop {
                    let next = match receive(&mut watcher) {
                        Ok(Response::Song(next)) => {
                            song = next;
                            continue;
                        }
                        Ok(Response::State(state)) => Some(with_song(*state, &song)),
                        _ => None,
                    };
                    let last = next.is_none();
                    let next = next.unwrap_or_else(|| {
                        let mut engine = Engine::new(0x10);
                        engine.lost("The program that was connected to the recorder closed or hangs.");
                        engine.state().clone()
                    });
                    let mut shown = shown.lock().unwrap_or_else(PoisonError::into_inner);
                    let changed = **shown != next;
                    if changed {
                        *shown = Arc::new(next);
                    }
                    drop(shown);
                    if let Some(wake) = on_change.as_ref().filter(|_| changed) {
                        wake();
                    }
                    if last {
                        return;
                    }
                }
            })
            .map_err(failed)?;
        Ok(Some(Self { commands: Mutex::new(commands), state, watcher: closer }))
    }
}

impl Desk for Client {
    fn state(&self) -> Arc<State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn send(&self, command: Command) -> Result<u64, SendError> {
        let mut stream = self.commands.lock().unwrap_or_else(PoisonError::into_inner);
        let why = match ask(&mut stream, &Request::Command(command)) {
            Ok(Response::Ok(number)) => return Ok(number),
            Ok(Response::Refused(refusal)) => return Err(refusal.into()),
            Ok(Response::Error(why)) => why,
            Ok(other) => format!("unexpected answer {other:?}"),
            Err(e) => e.to_string(),
        };
        // An answer that comes too late would pass for the next command's, so
        // end both connections. Either may be closed already.
        let _ = stream.get_ref().shutdown(Shutdown::Both);
        let _ = self.watcher.shutdown(Shutdown::Both);
        Err(SendError::Disconnected(why))
    }
}
