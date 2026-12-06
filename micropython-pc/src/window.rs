//! The window (the `gui` feature): the TTGO T-Display's screen, scaled up,
//! and its two buttons, for scripts that use `display` and `buttons`
//! (`ttgo`). Click the buttons, or press A or Left (LEFT) and D or Right (RIGHT);
//! holding one is a long press, as on the board.
//!
//! The interpreter runs on its own thread; the window needs the program's
//! first thread (macOS insists), which waits until a script asks for it.
//! Closing the window ends `mpy-cli`. A script that ends leaves its picture
//! up, as a board does, until the window is closed (then with the script's
//! exit status).

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use eframe::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, Event, FontId, Key, Pos2, Rect, Sense, Stroke,
    StrokeKind, TextureHandle, TextureOptions, Vec2, ViewportCommand,
};

use crate::ttgo::{self, HEIGHT, WIDTH};

/// A script asks for the window.
static OPEN: OnceLock<Mutex<Sender<()>>> = OnceLock::new();
/// The window is up (or being made).
static UP: AtomicBool = AtomicBool::new(false);
/// The script ended, with this exit status.
static FINISHED: AtomicBool = AtomicBool::new(false);
static STATUS: AtomicI32 = AtomicI32::new(0);
/// The window's title.
static TITLE: OnceLock<String> = OnceLock::new();

const BOARD: Color32 = Color32::from_rgb(0x1d, 0x23, 0x2b);
const BEZEL: Color32 = Color32::from_rgb(0x05, 0x06, 0x08);
const KEY: Color32 = Color32::from_rgb(0x3a, 0x44, 0x52);
const KEY_DOWN: Color32 = Color32::from_rgb(0xf0, 0x9a, 0x2c);
const LABEL: Color32 = Color32::from_rgb(0xd8, 0xdd, 0xe3);
const HINT: Color32 = Color32::from_rgb(0x84, 0x8f, 0x9c);

/// Space around the screen and below it for the buttons, in points.
const MARGIN: f32 = 20.0;
const BUTTONS: f32 = 64.0;
const SCALE: f32 = 3.0;
/// The longest the window goes without looking for a new picture.
const LOOK: Duration = Duration::from_millis(250);

/// Keys for LEFT and RIGHT.
const KEYS: [[Key; 2]; 2] = [[Key::ArrowLeft, Key::A], [Key::ArrowRight, Key::D]];

/// The window's title: `mpy-cli: script.py`.
pub fn set_title(title: String) {
    let _ = TITLE.set(title);
}

fn title() -> String {
    TITLE.get().cloned().unwrap_or_else(|| "mpy-cli".into())
}

/// Called (once) at a script's first `display` or `buttons` call.
fn request() {
    if let Some(open) = OPEN.get() {
        let _ = open.lock().unwrap_or_else(|e| e.into_inner()).send(());
    }
}

/// On the program's first thread, while `python` runs the interpreter:
/// waits for a script to ask for the window, then shows it until it's
/// closed. Returns if the interpreter's thread ends first.
pub fn serve(python: &JoinHandle<()>) {
    let (tx, rx): (Sender<()>, Receiver<()>) = channel();
    let _ = OPEN.set(Mutex::new(tx));
    ttgo::set_show(request);
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(()) => break,
            Err(RecvTimeoutError::Timeout) if !python.is_finished() => {}
            Err(_) => return,
        }
    }
    UP.store(true, Ordering::Relaxed);
    let size = Vec2::new(
        WIDTH as f32 * SCALE + 2.0 * MARGIN,
        HEIGHT as f32 * SCALE + 2.0 * MARGIN + BUTTONS,
    );
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title())
            .with_inner_size(size)
            .with_min_inner_size(Vec2::new(WIDTH as f32 + 2.0 * MARGIN, 260.0)),
        ..Default::default()
    };
    let result = eframe::run_native(
        "mpy-cli",
        options,
        Box::new(|cc| {
            let ctx = cc.egui_ctx.clone();
            ttgo::set_wake(Box::new(move || ctx.request_repaint()));
            Ok(Box::new(Window::default()))
        }),
    );
    match result {
        // Closed: the end
        Ok(()) => std::process::exit(if FINISHED.load(Ordering::Relaxed) {
            STATUS.load(Ordering::Relaxed)
        } else {
            0
        }),
        Err(err) => {
            // No display (a terminal over SSH, CI): the script goes on unseen.
            // One write, so it doesn't mix with the script's output
            let err = err.to_string().replace('\n', " ");
            let message = format!("mpy-cli: no window for the screen ({err})\n");
            let _ = std::io::Write::write_all(&mut std::io::stderr(), message.as_bytes());
            UP.store(false, Ordering::Relaxed);
        }
    }
}

/// The script ended with `status`: with the window up, its picture stays
/// until the window is closed (which ends the program with `status`).
pub fn finished(status: i32) {
    if !UP.load(Ordering::Relaxed) {
        return;
    }
    STATUS.store(status, Ordering::Relaxed);
    FINISHED.store(true, Ordering::Relaxed);
    ttgo::wake();
    while UP.load(Ordering::Relaxed) {
        std::thread::park_timeout(Duration::from_millis(200));
    }
}

#[derive(Default)]
struct Window {
    texture: Option<TextureHandle>,
    version: Option<u64>,
    /// Each button's state as last sent to the script.
    held: [bool; 2],
    finished: bool,
}

impl Window {
    /// The script's latest picture, as a texture.
    fn picture(&mut self, ctx: &egui::Context) -> egui::TextureId {
        let screen = ttgo::panel().screen();
        if self.version != Some(screen.version) || self.texture.is_none() {
            let pixels = if screen.backlight {
                screen
                    .pixels
                    .iter()
                    .map(|&p| {
                        let [r, g, b] = ttgo::rgb888(p);
                        Color32::from_rgb(r, g, b)
                    })
                    .collect()
            } else {
                vec![Color32::BLACK; WIDTH * HEIGHT]
            };
            let image = ColorImage::new([WIDTH, HEIGHT], pixels);
            match &mut self.texture {
                Some(texture) => texture.set(image, TextureOptions::NEAREST),
                None => {
                    self.texture = Some(ctx.load_texture("screen", image, TextureOptions::NEAREST))
                }
            }
            self.version = Some(screen.version);
        }
        self.texture.as_ref().expect("made above").id()
    }

    /// One button: drawn, and its presses passed on to the script.
    fn button(&mut self, ui: &mut egui::Ui, index: usize, rect: Rect, label: &str) {
        let response = ui.interact(
            rect,
            ui.scope_id().with(("button", index)),
            Sense::click_and_drag(),
        );
        let (key_down, key_tapped) = ui.input(|i| {
            let down = KEYS[index].iter().any(|&k| i.key_down(k));
            let tapped = i.events.iter().any(|e| {
                matches!(e, Event::Key { key, pressed: true, repeat: false, .. }
                    if KEYS[index].contains(key))
            });
            (down, tapped)
        });
        let down = key_down || response.is_pointer_button_down_on();
        let panel = ttgo::panel();
        if down != self.held[index] {
            panel.push_edge(index, down);
            self.held[index] = down;
        } else if !down && (key_tapped || response.clicked()) {
            // Pressed and let go between two frames
            panel.push_edge(index, true);
            panel.push_edge(index, false);
        }
        let painter = ui.painter();
        let fill = if down { KEY_DOWN } else { KEY };
        painter.rect_filled(rect, CornerRadius::same(10), fill);
        if response.hovered() && !down {
            painter.rect_stroke(
                rect,
                CornerRadius::same(10),
                Stroke::new(1.0, LABEL),
                StrokeKind::Inside,
            );
        }
        let color = if down { Color32::BLACK } else { LABEL };
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(17.0),
            color,
        );
    }
}

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // The script wakes the window after drawing; a look now and then
        // anyway, in case a wake-up came while the window was being mapped
        ctx.request_repaint_after(LOOK);
        if FINISHED.load(Ordering::Relaxed) && !self.finished {
            self.finished = true;
            ctx.send_viewport_cmd(ViewportCommand::Title(format!("{} (finished)", title())));
        }
        let area = ui.max_rect();
        ui.painter().rect_filled(area, CornerRadius::ZERO, BOARD);

        // The screen: as big as fits, in whole pixels when it can be
        let room = Vec2::new(
            area.width() - 2.0 * MARGIN,
            area.height() - 2.0 * MARGIN - BUTTONS,
        );
        let fit = (room.x / WIDTH as f32)
            .min(room.y / HEIGHT as f32)
            .max(0.25);
        let scale = if fit >= 1.0 { fit.floor() } else { fit };
        let size = Vec2::new(WIDTH as f32 * scale, HEIGHT as f32 * scale);
        let top = area.top() + MARGIN + ((room.y - size.y) / 2.0).max(0.0);
        let screen = Rect::from_min_size(Pos2::new(area.center().x - size.x / 2.0, top), size);
        let texture = self.picture(&ctx);
        ui.painter()
            .rect_filled(screen.expand(8.0), CornerRadius::same(6), BEZEL);
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        ui.painter().image(texture, screen, uv, Color32::WHITE);

        // The buttons under the screen's two ends, and how to press them
        let y = screen.bottom() + 20.0;
        let width = (size.x / 3.0).clamp(90.0, 180.0);
        let left = Rect::from_min_size(Pos2::new(screen.left(), y), Vec2::new(width, 40.0));
        let right =
            Rect::from_min_size(Pos2::new(screen.right() - width, y), Vec2::new(width, 40.0));
        self.button(ui, 0, left, "LEFT");
        self.button(ui, 1, right, "RIGHT");
        let hint = if self.finished {
            "the script has ended"
        } else {
            "keys: A and D, or the arrows\nhold: a long press"
        };
        ui.painter().text(
            Pos2::new(screen.center().x, left.center().y),
            Align2::CENTER_CENTER,
            hint,
            FontId::proportional(12.0),
            HINT,
        );
    }
}
