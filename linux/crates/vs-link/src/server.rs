use crate::{LINE_LIMIT, Question, Request, Response, SendError, worker::Shared};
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
    thread::Builder::new()
        .name("vs-socket".into())
        .spawn(move || {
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
                    // The client may have gone already; either way it is closed.
                    let _ = reply(
                        &mut stream,
                        &Response::Error("Too many connections.".into()),
                    );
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
    let mut reader = BufReader::new(stream.try_clone()?);
    loop {
        let mut line = Vec::new();
        reader
            .by_ref()
            .take(LINE_LIMIT)
            .read_until(b'\n', &mut line)?;
        if line.is_empty() {
            return Ok(());
        }
        if line.last() != Some(&b'\n') {
            return reply(
                &mut stream,
                &Response::Error("The request is too long or incomplete.".into()),
            );
        }
        let response = match serde_json::from_slice(&line) {
            Err(e) => Response::Error(format!("Not a request: {e}")),
            Ok(Request::Ask {
                ask: Question::Watch,
            }) => return watch(&mut stream, shared),
            Ok(Request::Ask {
                ask: Question::State,
            }) => Response::State(Box::new((*shared.state()).clone())),
            Ok(Request::Command(command)) => match shared.command(command) {
                Ok(()) => Response::Ok,
                Err(SendError::Refused(refusal)) => Response::Refused(refusal),
                Err(e) => Response::Error(e.to_string()),
            },
        };
        reply(&mut stream, &response)?;
    }
}

fn watch(stream: &mut UnixStream, shared: &Shared) -> io::Result<()> {
    let mut version = 0;
    while let Some((next, state)) = shared.wait(version) {
        version = next;
        reply(stream, &Response::State(Box::new((*state).clone())))?;
        thread::sleep(FRAME);
    }
    Ok(())
}
