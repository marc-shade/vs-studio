use crate::{Desk, LinkError, Question, Request, Response, SOCKET, SendError, runtime_dir};
use std::{
    io::{self, BufRead, BufReader, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    thread,
    time::Duration,
};
use vs_engine::{Command, Engine, State};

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

impl Client {
    /// `None` when no program is connected to the recorder.
    pub fn connect(
        dir: Option<&Path>,
        on_change: Option<Box<dyn Fn() + Send>>,
    ) -> Result<Option<Self>, LinkError> {
        let path = dir.map_or_else(runtime_dir, |d| Ok(d.into()))?.join(SOCKET);
        let open = || UnixStream::connect(&path).map(BufReader::new);
        let failed = |e| LinkError::Io(path.clone(), e);
        let mut watcher = match open() {
            Ok(stream) => stream,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(failed(e)),
        };
        let commands = open().map_err(failed)?;
        commands
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(2)))
            .map_err(failed)?;
        let first = match ask(
            &mut watcher,
            &Request::Ask {
                ask: Question::Watch,
            },
        )
        .map_err(failed)?
        {
            Response::State(state) => Arc::new(*state),
            other => return Err(LinkError::Midi(format!("unexpected answer {other:?}"))),
        };
        let closer = watcher.get_ref().try_clone().map_err(failed)?;
        let state = Arc::new(Mutex::new(first));
        let shown = state.clone();
        thread::Builder::new()
            .name("vs-watch".into())
            .spawn(move || {
                loop {
                    let next = receive(&mut watcher);
                    let last = !matches!(next, Ok(Response::State(_)));
                    let next = match next {
                        Ok(Response::State(state)) => *state,
                        _ => {
                            let mut engine = Engine::new(0x10);
                            engine.lost("The program that was connected to the recorder closed.");
                            engine.state().clone()
                        }
                    };
                    *shown.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(next);
                    if let Some(wake) = &on_change {
                        wake();
                    }
                    if last {
                        return;
                    }
                }
            })
            .map_err(failed)?;
        Ok(Some(Self {
            commands: Mutex::new(commands),
            state,
            watcher: closer,
        }))
    }
}

impl Desk for Client {
    fn state(&self) -> Arc<State> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn send(&self, command: Command) -> Result<(), SendError> {
        let mut stream = self.commands.lock().unwrap_or_else(PoisonError::into_inner);
        match ask(&mut stream, &Request::Command(command)) {
            Ok(Response::Ok) => Ok(()),
            Ok(Response::Refused(refusal)) => Err(refusal.into()),
            Ok(other) => Err(SendError::Disconnected(format!(
                "unexpected answer {other:?}"
            ))),
            Err(e) => Err(SendError::Disconnected(e.to_string())),
        }
    }
}
