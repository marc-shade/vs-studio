use crate::{HEARTBEAT, LINE_LIMIT, PATIENCE, Question, Request, Response, SendError, worker::Shared};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

const CLIENT_LIMIT: usize = 16;
/// Shortest time between two states sent to a watching client.
const FRAME: Duration = Duration::from_millis(15);

pub(crate) fn spawn(listener: UnixListener, shared: Arc<Shared>) -> io::Result<()> {
    let clients = Arc::new(AtomicUsize::new(0));
    thread::Builder::new().name("vs-socket".into()).spawn(move || {
        for stream in listener.incoming() {
            if shared.closing() {
                return;
            }
            let Ok(mut stream) = stream else {
                thread::sleep(FRAME);
                continue;
            };
            if clients.fetch_add(1, Ordering::Relaxed) >= CLIENT_LIMIT {
                clients.fetch_sub(1, Ordering::Relaxed);
                thread::spawn(move || {
                    // Its question has to be read, or closing would discard
                    // the answer. The client may have gone already.
                    let _ = stream.set_read_timeout(Some(PATIENCE));
                    let _ = BufReader::new(&stream).take(LINE_LIMIT).read_until(b'\n', &mut Vec::new());
                    let _ = reply(&mut stream, &Response::Error("Too many connections.".into()));
                });
                continue;
            }
            let (shared, clients) = (shared.clone(), clients.clone());
            thread::spawn(move || {
                // An error here means the client went away.
                let _ = serve(stream, &shared);
                clients.fetch_sub(1, Ordering::Relaxed);
            });
        }
    })?;
    Ok(())
}

fn reply(stream: &mut UnixStream, response: &Response) -> io::Result<()> {
    let mut line = serde_json::to_vec(response)?;
    line.push(b'\n');
    stream.write_all(&line)
}

fn serve(mut stream: UnixStream, shared: &Shared) -> io::Result<()> {
    // A client that was stopped must not hold its place for ever.
    stream.set_write_timeout(Some(PATIENCE))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    loop {
        let mut line = Vec::new();
        reader.by_ref().take(LINE_LIMIT).read_until(b'\n', &mut line)?;
        if line.is_empty() {
            return Ok(());
        }
        if line.last() != Some(&b'\n') {
            return reply(&mut stream, &Response::Error("The request is too long or incomplete.".into()));
        }
        let response = match serde_json::from_slice(&line) {
            Err(e) => Response::Error(format!("Not a request: {e}")),
            Ok(Request::Ask { ask: Question::Watch }) => return watch(&mut stream, shared),
            Ok(Request::Ask { ask: Question::State }) => Response::State(Box::new((*shared.state()).clone())),
            Ok(Request::Command(command)) => match shared.command(command) {
                Ok(number) => Response::Ok(number),
                Err(SendError::Refused(refusal)) => Response::Refused(refusal),
                Err(e) => Response::Error(e.to_string()),
            },
        };
        reply(&mut stream, &response)?;
    }
}

fn watch(stream: &mut UnixStream, shared: &Shared) -> io::Result<()> {
    let mut version = 0;
    let mut song = None;
    // Also says something when nothing changed. The client knows by that that
    // we still run, and we learn from it whether the client is still there.
    while let Some((next, state)) = shared.wait(version, HEARTBEAT) {
        version = next;
        // It is long and changes seldom, so it goes out only when it did.
        if song.as_ref() != Some(&state.session.song) {
            song = Some(state.session.song.clone());
            reply(stream, &Response::Song(state.session.song.clone()))?;
        }
        reply(stream, &Response::State(Box::new((*state).clone())))?;
        thread::sleep(FRAME);
    }
    Ok(())
}
