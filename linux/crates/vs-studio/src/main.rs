//! VS Studio for Linux.

use clap::Parser;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::Duration,
};
use vs_engine::{Command, Engine, Link as Status, State};
use vs_link::{Client, Desk, Link, LinkError, Options, SendError, Target, settings_file};
use vs_studio::{console::Console, theme};

const RETRY: Duration = Duration::from_secs(1);

#[derive(Parser)]
#[command(version, about = "Mixer and transport for the Roland VS-1680")]
struct Args {
    /// MIDI interface to use, by part of its name. Without it, every interface is asked.
    #[arg(long)]
    port: Option<String>,
    /// Use the recorder model: its sending and its receiving pipe.
    #[arg(long, num_args = 2, value_names = ["FROM", "TO"], conflicts_with = "port")]
    pipes: Option<Vec<PathBuf>>,
}

/// Stands in for a connection that could not be made.
struct Failed(Arc<State>);

impl Desk for Failed {
    fn state(&self) -> Arc<State> {
        self.0.clone()
    }
    fn send(&self, _: Command) -> Result<u64, SendError> {
        Err(SendError::Disconnected(self.0.notice.clone()))
    }
}

impl Failed {
    fn new(why: &str) -> Box<Self> {
        let mut engine = Engine::new(0x10);
        engine.lost(why);
        Box::new(Self(Arc::new(engine.state().clone())))
    }
}

type Connection = (Box<dyn Desk>, bool);

struct App {
    console: Console,
    desk: Box<dyn Desk>,
    /// Our own link looks for the recorder by itself. Anything else is replaced
    /// when it ends.
    own: bool,
    target: Target,
    /// A connection being made. The other program can be slow to answer, and
    /// the window must not wait for it.
    next: Option<Receiver<Connection>>,
}

impl App {
    fn new(ctx: &egui::Context, target: Target) -> Self {
        let next = Some(reconnect(ctx, &target, Duration::ZERO));
        let desk = Failed::new("Connecting.");
        let mut console = Console::default();
        console.wake(ctx);
        Self { console, desk, own: false, target, next }
    }
}

fn reconnect(ctx: &egui::Context, target: &Target, after: Duration) -> Receiver<Connection> {
    let (done, next) = mpsc::channel();
    let (ctx, target) = (ctx.clone(), target.clone());
    thread::spawn(move || {
        thread::sleep(after);
        // This fails only when the window has closed.
        let _ = done.send(connect(&ctx, &target));
        ctx.request_repaint();
    });
    next
}

/// Owns the recorder, or shares the connection of the program that does.
fn connect(ctx: &egui::Context, target: &Target) -> Connection {
    let repaint = || {
        let ctx = ctx.clone();
        move || ctx.request_repaint()
    };
    let options = Options {
        target: target.clone(),
        runtime_dir: None,
        settings: settings_file(),
        on_change: Some(Box::new(repaint())),
    };
    let error = match Link::start(options) {
        Ok(link) => return (Box::new(link), true),
        Err(LinkError::InUse) => match Client::connect(None, Some(Box::new(repaint()))) {
            Ok(Some(client)) => return (Box::new(client), false),
            Ok(None) => LinkError::InUse,
            Err(e) => e,
        },
        Err(e) => e,
    };
    (Failed::new(&error.to_string()), false)
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        match self.next.as_ref().map(Receiver::try_recv) {
            Some(Ok(connection)) => {
                (self.desk, self.own) = connection;
                self.next = None;
            }
            Some(Err(TryRecvError::Empty)) => return,
            Some(Err(TryRecvError::Disconnected)) | None => {}
        }
        if !self.own && self.desk.state().link == Status::Lost {
            self.next = Some(reconnect(ctx, &self.target, RETRY));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.console.ui(ui, &*self.desk);
    }
}

fn main() -> eframe::Result {
    let args = Args::parse();
    let target = match (args.port, args.pipes.as_deref()) {
        (Some(name), _) => Target::Named(name),
        (_, Some([rx, tx])) => Target::Pipes { rx: rx.clone(), tx: tx.clone() },
        _ => Target::Auto,
    };
    let viewport = egui::ViewportBuilder::default()
        .with_title("VS Studio")
        .with_app_id("vs-studio")
        .with_inner_size([1600.0, 900.0])
        .with_min_inner_size([900.0, 460.0]);
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "vs-studio",
        options,
        Box::new(|cc| {
            theme::install(&cc.egui_ctx);
            Ok(Box::new(App::new(&cc.egui_ctx, target)))
        }),
    )
}
