//! VS Studio for Linux.

use clap::Parser;
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use vs_engine::{Command, Engine, Link as Status, State};
use vs_link::{Client, Desk, Link, LinkError, Options, SendError, Target};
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
    fn send(&self, _: Command) -> Result<(), SendError> {
        Err(SendError::Disconnected(self.0.notice.clone()))
    }
}

struct App {
    console: Console,
    desk: Box<dyn Desk>,
    /// Our own link looks for the recorder by itself. Anything else is replaced
    /// when it ends.
    own: bool,
    target: Target,
    tried: Instant,
}

impl App {
    fn new(ctx: &egui::Context, target: Target) -> Self {
        let (desk, own) = connect(ctx, &target);
        Self { console: Console::default(), desk, own, target, tried: Instant::now() }
    }
}

/// Owns the recorder, or shares the connection of the program that does.
fn connect(ctx: &egui::Context, target: &Target) -> (Box<dyn Desk>, bool) {
    let repaint = || {
        let ctx = ctx.clone();
        move || ctx.request_repaint()
    };
    let options = Options { target: target.clone(), runtime_dir: None, on_change: Some(Box::new(repaint())) };
    let error = match Link::start(options) {
        Ok(link) => return (Box::new(link), true),
        Err(LinkError::InUse) => match Client::connect(None, Some(Box::new(repaint()))) {
            Ok(Some(client)) => return (Box::new(client), false),
            Ok(None) => LinkError::InUse,
            Err(e) => e,
        },
        Err(e) => e,
    };
    let mut engine = Engine::new(0x10);
    engine.lost(&error.to_string());
    (Box::new(Failed(Arc::new(engine.state().clone()))), false)
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if self.own || self.desk.state().link != Status::Lost {
            return;
        }
        if self.tried.elapsed() >= RETRY {
            (self.desk, self.own) = connect(ctx, &self.target);
            self.tried = Instant::now();
        }
        ctx.request_repaint_after(RETRY);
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
