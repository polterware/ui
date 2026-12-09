//! What a page of live working bots costs, on the CPU path or the GPU path.
//!
//! `BOTS_PATH=cpu|gpu cargo run --release -p polterware-bots-load --features gpu -- 5`
//! opens one window with N live working 40px bots, lets them warm up for three seconds, then
//! reports for fifteen seconds, once per second, the process's own CPU time (`getrusage`,
//! user + sys) and, at the end, the average interval between painted frames.
//!
//! Every bot is a distinct agent, so each one owns its (agent, state, size, scale) frame and
//! the count is what varies. `BOTS_PATH=cpu` forces the CPU image path even in a build with
//! `gpu-bots`; `BOTS_PATH=gpu` needs a build with it. N = 0 measures the window alone, the
//! baseline both paths include. The window closes when the run ends.
//!
//! The figures are the process's, so they include layout, the window's own drawing, and the
//! bots' simulation; only the bots' rasterizer changes between the two paths.

use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use gpui::{
    App, AppContext as _, Bounds, Context, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Render, Style, Window, WindowBackgroundAppearance, WindowBounds,
    WindowKind, WindowOptions, div, prelude::*, px, size,
};
use polterware_ui::bots::agent_avatar_live;
use polterware_ui::theme::Theme;

/// How long the window runs before the measurement starts.
const WARM_UP: Duration = Duration::from_secs(3);
/// How many one-second samples the measurement takes.
const SAMPLES: usize = 15;
/// The bots' layout size, as the apps draw a row's bot.
const BOT_SIZE_PX: f32 = 40.0;

fn main() {
    let n: usize = std::env::args()
        .nth(1)
        .and_then(|arg| arg.parse().ok())
        .unwrap_or_else(|| {
            eprintln!(
                "usage: polterware-bots-load <bots>  (BOTS_PATH=cpu|gpu; 0 is the window alone)"
            );
            std::process::exit(2);
        });
    let path = std::env::var("BOTS_PATH").unwrap_or_else(|_| {
        if cfg!(feature = "gpu") {
            "gpu".to_string()
        } else {
            "cpu".to_string()
        }
    });
    match path.as_str() {
        "cpu" => polterware_ui::bots_path::force_cpu_path(true),
        "gpu" if cfg!(feature = "gpu") => polterware_ui::bots_path::force_cpu_path(false),
        "gpu" => {
            eprintln!("BOTS_PATH=gpu needs --features gpu");
            std::process::exit(2);
        }
        other => {
            eprintln!("BOTS_PATH must be cpu or gpu, not {other}");
            std::process::exit(2);
        }
    }
    println!(
        "bots_load n={n} path={path} size={BOT_SIZE_PX}px warm_up={}s samples={SAMPLES}",
        WARM_UP.as_secs()
    );

    gpui::Application::new()
        .with_assets(polterware_ui::IconAssets)
        .run(move |cx: &mut App| {
            polterware_ui::theme::set_root_rem(13.0);
            polterware_ui::init(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(900.0), px(620.0)),
                    cx,
                ))),
                kind: WindowKind::Normal,
                window_background: WindowBackgroundAppearance::Opaque,
                ..Default::default()
            };
            cx.open_window(options, |_, cx| {
                cx.new(|_| BotsLoad {
                    agents: agent_names(n),
                })
            })
            .expect("bots_load window");
            cx.activate(true);
            measure(cx, n, path);
        });
}

/// The frame meter's last paint, the intervals it summed, and how many it summed.
static LAST_PAINT_NS: AtomicU64 = AtomicU64::new(0);
static INTERVAL_SUM_NS: AtomicU64 = AtomicU64::new(0);
static INTERVALS: AtomicU64 = AtomicU64::new(0);

fn now_ns() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

fn record_paint() {
    let now = now_ns();
    let previous = LAST_PAINT_NS.swap(now, Ordering::Relaxed);
    if previous != 0 && now > previous {
        INTERVAL_SUM_NS.fetch_add(now - previous, Ordering::Relaxed);
        INTERVALS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Starts the measurement window at now, so the first interval inside it counts from here.
fn reset_paints() {
    LAST_PAINT_NS.store(now_ns(), Ordering::Relaxed);
    INTERVAL_SUM_NS.store(0, Ordering::Relaxed);
    INTERVALS.store(0, Ordering::Relaxed);
}

fn painted_frames() -> u64 {
    INTERVALS.load(Ordering::Relaxed)
}

fn average_frame_ms() -> f64 {
    let intervals = painted_frames();
    if intervals == 0 {
        return 0.0;
    }
    INTERVAL_SUM_NS.load(Ordering::Relaxed) as f64 / intervals as f64 / 1e6
}

/// The process's CPU time so far, user plus system, in seconds.
fn cpu_seconds() -> f64 {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
        return 0.0;
    }
    let timeval = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    timeval(usage.ru_utime) + timeval(usage.ru_stime)
}

/// Warms the window up, then samples once a second and closes it.
fn measure(cx: &mut App, n: usize, path: String) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(WARM_UP).await;
        reset_paints();
        let (start_cpu, start_at) = (cpu_seconds(), Instant::now());
        let (mut previous_cpu, mut previous_at) = (start_cpu, start_at);
        for second in 1..=SAMPLES {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let (cpu, at) = (cpu_seconds(), Instant::now());
            let used = (cpu - previous_cpu).max(0.0);
            let wall = at.duration_since(previous_at).as_secs_f64().max(1e-3);
            println!(
                "t=+{second:02}s cpu={used:.3}s {:.1}% core frames={} avg={:.1}ms",
                100.0 * used / wall,
                painted_frames(),
                average_frame_ms()
            );
            previous_cpu = cpu;
            previous_at = at;
        }
        let frames = painted_frames();
        let average = average_frame_ms();
        let wall = previous_at.duration_since(start_at).as_secs_f64().max(1e-3);
        let share = 100.0 * (previous_cpu - start_cpu).max(0.0) / wall;
        if frames == 0 {
            println!("bots_load: no frames painted; is the window in front?");
        }
        println!(
            "RESULT n={n} path={path} cpu%={share:.1} avg_frame_ms={average:.1} frames={frames}"
        );
        let _ = cx.update(|cx| cx.quit());
    })
    .detach();
}

struct BotsLoad {
    /// One agent per bot, so every bot owns its frames instead of sharing them.
    agents: Vec<&'static str>,
}

/// The bots' agent names, leaked once: a live bot's element borrows its agent for as long as
/// the element lives, and the names must outlive every render of the window.
fn agent_names(n: usize) -> Vec<&'static str> {
    (0..n)
        .map(|bot| &*Box::leak(format!("bots-load-{bot}").into_boxed_str()))
        .collect()
}

impl Render for BotsLoad {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::global(cx);
        div()
            .size_full()
            .flex()
            .flex_wrap()
            .gap(px(16.0))
            .p(px(24.0))
            .bg(theme.color_app_background)
            .children(
                self.agents
                    .iter()
                    .map(|agent| agent_avatar_live(agent, "running", BOT_SIZE_PX)),
            )
            .child(FrameMeter)
    }
}

/// Marks each painted frame, so the run can average the interval between them.
struct FrameMeter;

impl IntoElement for FrameMeter {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for FrameMeter {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (window.request_layout(Style::default(), [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        _window: &mut Window,
        _cx: &mut App,
    ) {
        record_paint();
    }
}
