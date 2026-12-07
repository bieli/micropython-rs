//! The window (the `gui` feature): the TTGO T-Display's screen, scaled up,
//! and its two buttons, for scripts that use `display` and `buttons`
//! (`ttgo`); beside them, controls for the analog inputs a script reads
//! (`analog`: a level, a wave, noise; the battery's presets). Click the buttons, or press A or Left (LEFT) and D or Right (RIGHT);
//! holding one is a long press, as on the board.
//!
//! The interpreter runs on its own thread; the window needs the program's
//! first thread (macOS insists), which waits until a script asks for it.
//! Closing the window ends `mpy-cli`. A script that ends leaves its picture
//! up, as a board does, until the window is closed (then with the script's
//! exit status).

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::OnceLock;
use std::thread::JoinHandle;
use std::time::Duration;

use eframe::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, Event, FontId, Key, Pos2, Rect, Sense, Stroke,
    StrokeKind, TextureHandle, TextureOptions, Vec2, ViewportCommand,
};

use crate::analog::{self, Input, Wave};
use crate::ttgo::{self, HEIGHT, WIDTH};

/// A script asked for the window.
static WANTED: AtomicBool = AtomicBool::new(false);
/// The window is up, or wanted and being made.
static UP: AtomicBool = AtomicBool::new(false);
/// The script ended, with this exit status.
static FINISHED: AtomicBool = AtomicBool::new(false);
static STATUS: AtomicI32 = AtomicI32::new(0);
/// `--no-window`: scripts never get the window.
static OFF: AtomicBool = AtomicBool::new(false);
/// The window's title.
static TITLE: OnceLock<String> = OnceLock::new();

const BOARD: Color32 = Color32::from_rgb(0x1d, 0x23, 0x2b);
const BEZEL: Color32 = Color32::from_rgb(0x05, 0x06, 0x08);
const KEY: Color32 = Color32::from_rgb(0x3a, 0x44, 0x52);
const KEY_DOWN: Color32 = Color32::from_rgb(0xf0, 0x9a, 0x2c);
const LABEL: Color32 = Color32::from_rgb(0xd8, 0xdd, 0xe3);
const HINT: Color32 = Color32::from_rgb(0x84, 0x8f, 0x9c);
const PANEL_BG: Color32 = Color32::from_rgb(0x16, 0x1a, 0x20);

/// Space around the screen and below it for the buttons, in points.
const MARGIN: f32 = 20.0;
const BUTTONS: f32 = 64.0;
const SCALE: f32 = 3.0;
/// The analog inputs' column, on the right.
const PANEL: f32 = 290.0;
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

/// `--no-window`: the screen and the inputs stay unseen (scripts in a pipe,
/// in tests, on a desktop nobody watches); the script ends when it ends.
pub fn turn_off() {
    OFF.store(true, Ordering::Relaxed);
}

/// Called (once) at a script's first `display` or `buttons` call, or its
/// first analog reading.
fn request() {
    if OFF.load(Ordering::Relaxed) {
        return;
    }
    // Up from now: a script that ends at once still waits for its window
    // (`finished`), which `serve` makes or, without a display, gives up on
    UP.store(true, Ordering::SeqCst);
    WANTED.store(true, Ordering::SeqCst);
}

/// Before the interpreter's thread starts, so no request goes unheard.
pub fn install() {
    ttgo::set_show(request);
}

/// On the program's first thread, while `python` runs the interpreter:
/// waits for a script to ask for the window, then shows it until it's
/// closed. Returns if the interpreter's thread ends first.
pub fn serve(python: &JoinHandle<()>) {
    while !WANTED.load(Ordering::SeqCst) {
        if python.is_finished() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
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
            cc.egui_ctx.set_theme(egui::Theme::Dark);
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
    /// The inputs' column is up (the window grew for it).
    panel: bool,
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
        let mut area = ui.max_rect();
        ui.painter().rect_filled(area, CornerRadius::ZERO, BOARD);

        // The analog inputs a script has read, in a column on the right
        let mut inputs = analog::inputs();
        if !inputs.list().is_empty() {
            if !self.panel {
                self.panel = true;
                let size = area.size() + Vec2::new(PANEL, 0.0);
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
            }
            let column = Rect::from_min_max(Pos2::new(area.right() - PANEL, area.top()), area.max);
            area.max.x -= PANEL;
            inputs_panel(ui, column, inputs.list());
        }
        drop(inputs);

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

/// The controls of the analog inputs, in `rect`.
fn inputs_panel(ui: &mut egui::Ui, rect: Rect, inputs: &mut [Input]) {
    ui.painter().rect_filled(rect, CornerRadius::ZERO, PANEL_BG);
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(12.0)));
    ui.spacing_mut().slider_width = 150.0;
    egui::ScrollArea::vertical().show(&mut ui, |ui| {
        ui.label(egui::RichText::new("Analog inputs").strong().size(16.0));
        ui.label(egui::RichText::new("what the script reads, simulated").color(HINT));
        for input in inputs {
            ui.separator();
            let title = if input.is_battery() {
                "Battery (GPIO34 halves it)".to_string()
            } else {
                format!("GPIO{}", input.pin)
            };
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(title).strong());
                if let Some(mv) = input.last_mv {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(format!("{mv} mV"))
                                .color(KEY_DOWN)
                                .monospace(),
                        );
                    });
                }
            });
            let pin = input.pin;
            egui::ComboBox::from_id_salt(("wave", pin))
                .selected_text(input.wave.name())
                .show_ui(ui, |ui| {
                    for wave in Wave::ALL {
                        ui.selectable_value(&mut input.wave, wave, wave.name());
                    }
                });
            let max = input.max_level();
            ui.add(
                egui::Slider::new(&mut input.level, 0.0..=max)
                    .integer()
                    .suffix(" mV")
                    .text("level"),
            );
            if input.wave != Wave::Steady {
                ui.add(
                    egui::Slider::new(&mut input.swing, 0.0..=max / 2.0)
                        .integer()
                        .suffix(" mV")
                        .text("swing"),
                );
                ui.add(
                    egui::Slider::new(&mut input.period, 0.1..=60.0)
                        .logarithmic(true)
                        .suffix(" s")
                        .text("period"),
                );
            }
            ui.add(
                egui::Slider::new(&mut input.noise, 0.0..=200.0)
                    .integer()
                    .suffix(" mV")
                    .text("noise"),
            );
            if input.is_battery() {
                // The voltmeter's thresholds: under 3.0 V no cell (the
                // charger's 2.6-2.7 V), 3.3-4.2 V empty to full, over 4.25 V charging
                ui.horizontal_wrapped(|ui| {
                    for (name, mv) in [
                        ("USB only", 2650.0),
                        ("low", 3450.0),
                        ("full", 4150.0),
                        ("charging", 4300.0),
                    ] {
                        if ui.small_button(name).clicked() {
                            input.wave = Wave::Steady;
                            input.level = mv;
                        }
                    }
                });
            }
        }
    });
}
