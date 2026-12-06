//! The TTGO T-Display's `display` and `buttons` modules on a PC, so its apps
//! (`micropython-esp32/scripts/wifi_scanner.py`, `calculator.py`, `display_demo.py`) run
//! unchanged: the same calls, the same 240x135 RGB565 screen and the same
//! embedded-graphics fonts and shapes as the board's firmware
//! (`micropython-esp32/src/display_module.rs`, `buttons.rs`).
//!
//! The script draws into a frame buffer here; the window (`window`, the
//! `gui` feature) shows it and turns clicks and keys into button presses.
//! A script's first `display` or `buttons` call opens the window. Without
//! the window (a build without `gui`) drawing still works, unseen, and
//! `buttons.wait()` waits for Ctrl-C.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use embedded_graphics::mono_font::ascii::{FONT_10X20, FONT_6X10, FONT_8X13};
use embedded_graphics::mono_font::{MonoFont, MonoTextStyleBuilder};
use embedded_graphics::pixelcolor::raw::RawU16;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{
    Circle, Line, PrimitiveStyle, Rectangle, StyledDrawable, Triangle,
};
use embedded_graphics::text::{Baseline, Text};
use micropython_rs::{Arg, Error, HwFn, Module};

use crate::bridge::ABORT;

/// The TTGO T-Display's screen, landscape.
pub const WIDTH: usize = 240;
pub const HEIGHT: usize = 135;

const WHITE: i64 = 0xFFFF;

/// Coordinates and sizes beyond this are rejected, as on the board.
const MAX_EXTENT: i64 = 4096;

pub const DISPLAY_MODULE: Module = Module {
    name: "display",
    doc: "Draw on the 240x135 screen, in a window (colors are RGB565 ints)",
    functions: &[
        HwFn::new("fill", "color", "Fill the screen"),
        HwFn::new(
            "backlight",
            "on",
            "Backlight on (1) or off (0): the screen keeps its picture",
        ),
        HwFn::with_args("pixel", 2, 3, "x, y, [color]", "Set one pixel"),
        HwFn::with_args(
            "line",
            4,
            5,
            "x0, y0, x1, y1, [color]",
            "Line between two points",
        ),
        HwFn::with_args("hline", 3, 4, "x, y, w, [color]", "Horizontal line"),
        HwFn::with_args("vline", 3, 4, "x, y, h, [color]", "Vertical line"),
        HwFn::with_args("rect", 4, 5, "x, y, w, h, [color]", "Rectangle outline"),
        HwFn::with_args("fill_rect", 4, 5, "x, y, w, h, [color]", "Filled rectangle"),
        HwFn::with_args(
            "circle",
            3,
            4,
            "x, y, r, [color]",
            "Circle outline around x, y",
        ),
        HwFn::with_args("fill_circle", 3, 4, "x, y, r, [color]", "Filled circle"),
        HwFn::with_args(
            "triangle",
            6,
            7,
            "x0, y0, x1, y1, x2, y2, [color]",
            "Triangle outline",
        ),
        HwFn::with_args(
            "fill_triangle",
            6,
            7,
            "x0, y0, x1, y1, x2, y2, [color]",
            "Filled triangle",
        ),
        HwFn::with_args(
            "text",
            3,
            5,
            "x, y, s, [color], [bg]",
            "Text (6x10 font), top-left at x, y",
        ),
        HwFn::new("rgb", "r, g, b", "RGB565 color from 0-255 components"),
        HwFn::with_args(
            "number",
            3,
            5,
            "x, y, n, [color], [bg]",
            "Draw an integer; returns its width",
        ),
        HwFn::new("font", "size", "Text font: 1 = 6x10, 2 = 8x13, 3 = 10x20"),
        HwFn::new(
            "number_width",
            "n",
            "Width in pixels of n in the current font",
        ),
        HwFn::new(
            "text_width",
            "s",
            "Width in pixels of s in the current font",
        ),
        HwFn::new("font_height", "", "Height in pixels of the current font"),
    ],
    constants: &[
        ("WIDTH", WIDTH as i64),
        ("HEIGHT", HEIGHT as i64),
        ("BLACK", 0x0000),
        ("WHITE", WHITE),
        ("RED", 0xF800),
        ("GREEN", 0x07E0),
        ("BLUE", 0x001F),
        ("YELLOW", 0xFFE0),
        ("CYAN", 0x07FF),
        ("MAGENTA", 0xF81F),
        ("ORANGE", 0xFD20),
        ("GRAY", 0x8410),
    ],
};

pub const NONE: i64 = 0;
pub const LEFT: i64 = 1;
pub const RIGHT: i64 = 2;
pub const LEFT_LONG: i64 = 3;
pub const RIGHT_LONG: i64 = 4;
const LONG_MS: u64 = 600;
/// How often `wait()` looks at the buttons.
const POLL: Duration = Duration::from_millis(5);
const QUEUE_SIZE: usize = 8;

pub const BUTTONS_MODULE: Module = Module {
    name: "buttons",
    doc: "The window's LEFT and RIGHT buttons (short and long presses)",
    functions: &[
        HwFn::with_args(
            "wait",
            0,
            1,
            "[timeout_ms]",
            "Wait for an event; NONE on timeout",
        ),
        HwFn::new("get", "", "The next event, or NONE (doesn't wait)"),
        HwFn::new("pressed", "button", "1 while LEFT or RIGHT is held down"),
    ],
    constants: &[
        ("NONE", NONE),
        ("LEFT", LEFT),
        ("RIGHT", RIGHT),
        ("LEFT_LONG", LEFT_LONG),
        ("RIGHT_LONG", RIGHT_LONG),
        ("LONG_MS", LONG_MS as i64),
    ],
};

/// What the window shows.
pub struct Screen {
    /// RGB565, row by row.
    pub pixels: Vec<u16>,
    pub backlight: bool,
    /// Counts changes, so the window copies the picture only when it changed.
    pub version: u64,
}

/// A button going down or up in the window, and when.
pub struct Edge {
    pub button: usize,
    pub down: bool,
    pub at: Instant,
}

/// What the script and the window share.
pub struct Panel {
    screen: Mutex<Screen>,
    edges: Mutex<Vec<Edge>>,
    /// Set once the window is asked for.
    shown: AtomicBool,
}

static PANEL: OnceLock<Panel> = OnceLock::new();

/// Wakes the window up to show a new picture (set by the window).
static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
/// Opens the window (set by `main` in a build with one).
static SHOW: OnceLock<fn()> = OnceLock::new();

pub fn panel() -> &'static Panel {
    PANEL.get_or_init(|| Panel {
        screen: Mutex::new(Screen {
            pixels: vec![0; WIDTH * HEIGHT],
            backlight: true,
            version: 0,
        }),
        edges: Mutex::new(Vec::new()),
        shown: AtomicBool::new(false),
    })
}

impl Panel {
    pub fn screen(&self) -> MutexGuard<'_, Screen> {
        self.screen.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// From the window: a button went down or up.
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub fn push_edge(&self, button: usize, down: bool) {
        self.push_edge_at(button, down, Instant::now());
    }

    fn push_edge_at(&self, button: usize, down: bool, at: Instant) {
        let mut edges = self.edges.lock().unwrap_or_else(|e| e.into_inner());
        edges.push(Edge { button, down, at });
    }

    fn take_edges(&self) -> Vec<Edge> {
        std::mem::take(&mut *self.edges.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// The first use opens the window.
    fn show(&self) {
        if !self.shown.swap(true, Ordering::Relaxed) {
            if let Some(show) = SHOW.get() {
                show();
            }
        }
    }
}

/// Opens the window (at the first use of the screen, the buttons or an
/// analog input).
pub fn show() {
    panel().show();
}

/// How `main` opens the window.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub fn set_show(show: fn()) {
    let _ = SHOW.set(show);
}

/// How the window gets woken up after drawing.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub fn set_wake(wake: Box<dyn Fn() + Send + Sync>) {
    let _ = WAKE.set(wake);
}

pub fn wake() {
    if let Some(wake) = WAKE.get() {
        wake();
    }
}

/// The frame buffer as embedded-graphics draws on it: off-screen pixels
/// are left out (the board clips the same way).
struct Target<'a>(&'a mut [u16]);

impl DrawTarget for Target<'_> {
    type Color = Rgb565;
    type Error = core::convert::Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Rgb565>>,
    {
        for Pixel(p, color) in pixels {
            if (0..WIDTH as i32).contains(&p.x) && (0..HEIGHT as i32).contains(&p.y) {
                self.0[p.y as usize * WIDTH + p.x as usize] = color.into_storage();
            }
        }
        Ok(())
    }

    fn fill_solid(&mut self, area: &Rectangle, color: Rgb565) -> Result<(), Self::Error> {
        let area = area.intersection(&self.bounding_box());
        let Some(bottom_right) = area.bottom_right() else {
            return Ok(());
        };
        let value = color.into_storage();
        for y in area.top_left.y..=bottom_right.y {
            let row = y as usize * WIDTH;
            self.0[row + area.top_left.x as usize..=row + bottom_right.x as usize].fill(value);
        }
        Ok(())
    }
}

impl OriginDimensions for Target<'_> {
    fn size(&self) -> Size {
        Size::new(WIDTH as u32, HEIGHT as u32)
    }
}

fn color_from_rgb565(value: u16) -> Rgb565 {
    RawU16::new(value).into()
}

/// 8-bit RGB components packed as RGB565, like MicroPython's `color565()`.
fn rgb565(r: u8, g: u8, b: u8) -> u16 {
    Rgb565::new(r >> 3, g >> 2, b >> 3).into_storage()
}

/// RGB565 as 8-bit RGB, the way the panel shows it (the low bits repeat).
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub fn rgb888(value: u16) -> [u8; 3] {
    let color = color_from_rgb565(value);
    let (r, g, b) = (color.r(), color.g(), color.b());
    [
        (r << 3) | (r >> 2),
        (g << 2) | (g >> 4),
        (b << 3) | (b >> 2),
    ]
}

/// A shape outlined (1 px) or filled.
fn paint<S>(target: &mut Target<'_>, shape: &S, color: Rgb565, fill: bool)
where
    S: StyledDrawable<PrimitiveStyle<Rgb565>, Color = Rgb565>,
{
    let style = if fill {
        PrimitiveStyle::with_fill(color)
    } else {
        PrimitiveStyle::with_stroke(color, 1)
    };
    let _ = shape.draw_styled(&style, target);
}

/// The script's side: the font, the button states and their events.
pub struct Ttgo {
    font: &'static MonoFont<'static>,
    buttons: [ButtonState; 2],
    queue: Vec<i64>,
}

#[derive(Clone, Copy)]
struct ButtonState {
    down: bool,
    pressed_at: Instant,
    long_sent: bool,
}

impl Default for Ttgo {
    fn default() -> Self {
        let up = ButtonState {
            down: false,
            pressed_at: Instant::now(),
            long_sent: false,
        };
        Ttgo {
            font: &FONT_6X10,
            buttons: [up; 2],
            queue: Vec::new(),
        }
    }
}

impl Ttgo {
    /// Width in pixels of one character of the font.
    fn char_width(&self) -> i32 {
        (self.font.character_size.width + self.font.character_spacing) as i32
    }

    /// Runs `display.<name>(args)`.
    pub fn display(&mut self, name: &str, args: &[Arg<'_>]) -> Result<Option<i64>, Error> {
        let coord = |i: usize| -> Result<i32, Error> {
            let v = args[i].int()?;
            if (-MAX_EXTENT..=MAX_EXTENT).contains(&v) {
                Ok(v as i32)
            } else {
                Err(Error::ValueError)
            }
        };
        let size = |i: usize| -> Result<u32, Error> {
            let v = args[i].int()?;
            if (0..=MAX_EXTENT).contains(&v) {
                Ok(v as u32)
            } else {
                Err(Error::ValueError)
            }
        };
        let point = |i: usize| -> Result<Point, Error> { Ok(Point::new(coord(i)?, coord(i + 1)?)) };
        // An optional color at `i`: `default` if missing
        let color_or = |i: usize, default: i64| -> Result<Rgb565, Error> {
            let v = args.get(i).map_or(Ok(default), |a| a.int())?;
            u16::try_from(v)
                .map(color_from_rgb565)
                .map_err(|_| Error::ValueError)
        };
        let color = |i: usize| color_or(i, WHITE);
        let component = |i: usize| -> Result<u8, Error> {
            u8::try_from(args[i].int()?).map_err(|_| Error::ValueError)
        };

        // What only measures, or doesn't touch the screen
        match name {
            "font" => {
                self.font = match args[0].int()? {
                    1 => &FONT_6X10,
                    2 => &FONT_8X13,
                    3 => &FONT_10X20,
                    _ => return Err(Error::ValueError),
                };
                return Ok(None);
            }
            "number_width" => {
                let digits = args[0].int()?.to_string().len() as i32;
                return Ok(Some((digits * self.char_width()) as i64));
            }
            "text_width" => {
                let chars = args[0].str()?.chars().count() as i64;
                return Ok(Some(chars * self.char_width() as i64));
            }
            "font_height" => return Ok(Some(self.font.character_size.height as i64)),
            "rgb" => {
                let value = rgb565(component(0)?, component(1)?, component(2)?);
                return Ok(Some(value as i64));
            }
            _ => {}
        }

        let panel = panel();
        panel.show();
        let mut screen = panel.screen();
        let mut result = None;
        {
            let target = &mut Target(&mut screen.pixels);
            match name {
                "fill" => {
                    let _ = target.clear(color(0)?);
                }
                "backlight" => {}
                "pixel" => {
                    let _ = Pixel(point(0)?, color(2)?).draw(target);
                }
                "line" => {
                    let line = Line::new(point(0)?, point(2)?);
                    paint(target, &line, color(4)?, false);
                }
                "hline" | "vline" | "rect" | "fill_rect" => {
                    let (rect, color) = match name {
                        "hline" => (Rectangle::new(point(0)?, Size::new(size(2)?, 1)), color(3)?),
                        "vline" => (Rectangle::new(point(0)?, Size::new(1, size(2)?)), color(3)?),
                        _ => (
                            Rectangle::new(point(0)?, Size::new(size(2)?, size(3)?)),
                            color(4)?,
                        ),
                    };
                    let fill = name != "rect";
                    paint(target, &rect, color, fill);
                }
                "circle" | "fill_circle" => {
                    let circle = Circle::with_center(point(0)?, 2 * size(2)? + 1);
                    let fill = name == "fill_circle";
                    paint(target, &circle, color(3)?, fill);
                }
                "triangle" | "fill_triangle" => {
                    let triangle = Triangle::new(point(0)?, point(2)?, point(4)?);
                    let fill = name == "fill_triangle";
                    paint(target, &triangle, color(6)?, fill);
                }
                "text" => {
                    let (fg, bg) = (color(3)?, color_or(4, 0)?);
                    self.draw_text(target, coord(0)?, coord(1)?, args[2].str()?, fg, bg);
                }
                "number" => {
                    let (fg, bg) = (color(3)?, color_or(4, 0)?);
                    let text = args[2].int()?.to_string();
                    self.draw_text(target, coord(0)?, coord(1)?, &text, fg, bg);
                    result = Some(text.len() as i64 * self.char_width() as i64);
                }
                _ => return Err(Error::UnknownIdentifier),
            }
        }
        if name == "backlight" {
            screen.backlight = args[0].int()? != 0;
        }
        screen.version += 1;
        drop(screen);
        wake();
        Ok(result)
    }

    /// Text as the board draws it: characters outside printable ASCII
    /// (each byte of one) are `?`.
    fn draw_text(&self, target: &mut Target<'_>, x: i32, y: i32, s: &str, fg: Rgb565, bg: Rgb565) {
        let style = MonoTextStyleBuilder::new()
            .font(self.font)
            .text_color(fg)
            .background_color(bg)
            .build();
        let text: String = s
            .bytes()
            .map(|b| {
                if (0x20..0x7F).contains(&b) {
                    b as char
                } else {
                    '?'
                }
            })
            .collect();
        let _ = Text::with_baseline(&text, Point::new(x, y), style, Baseline::Top).draw(target);
    }

    /// Runs `buttons.<name>(args)`.
    pub fn buttons(&mut self, name: &str, args: &[Arg<'_>]) -> Result<Option<i64>, Error> {
        panel().show();
        match name {
            "get" => {
                self.poll();
                Ok(Some(self.pop()))
            }
            "wait" => {
                let timeout = match args.first() {
                    Some(arg) => Some(Duration::from_millis(
                        u64::try_from(arg.int()?).map_err(|_| Error::ValueError)?,
                    )),
                    None => None,
                };
                let start = Instant::now();
                loop {
                    self.poll();
                    let event = self.pop();
                    if event != NONE {
                        return Ok(Some(event));
                    }
                    if timeout.is_some_and(|t| start.elapsed() >= t) {
                        return Ok(Some(NONE));
                    }
                    if ABORT.load(Ordering::Relaxed) {
                        return Err(Error::Interrupted);
                    }
                    std::thread::sleep(POLL);
                }
            }
            "pressed" => {
                let index = match args[0].int()? {
                    LEFT => 0,
                    RIGHT => 1,
                    _ => return Err(Error::ValueError),
                };
                self.poll();
                Ok(Some(self.buttons[index].down as i64))
            }
            _ => Err(Error::UnknownIdentifier),
        }
    }

    /// The window's presses and releases since the last look, as the
    /// board's events: a short press on release, a long one once held for
    /// `LONG_MS` (on release at the latest, if the script was busy).
    fn poll(&mut self) {
        let long = Duration::from_millis(LONG_MS);
        for edge in panel().take_edges() {
            let state = &mut self.buttons[edge.button];
            if edge.down == state.down {
                continue;
            }
            state.down = edge.down;
            if edge.down {
                state.pressed_at = edge.at;
                state.long_sent = false;
            } else if !state.long_sent {
                let held = edge.at.duration_since(state.pressed_at);
                let events = if held >= long {
                    [LEFT_LONG, RIGHT_LONG]
                } else {
                    [LEFT, RIGHT]
                };
                self.push(events[edge.button]);
            }
        }
        for index in 0..2 {
            let state = &mut self.buttons[index];
            if state.down && !state.long_sent && state.pressed_at.elapsed() >= long {
                state.long_sent = true;
                self.push([LEFT_LONG, RIGHT_LONG][index]);
            }
        }
    }

    fn push(&mut self, event: i64) {
        if self.queue.len() < QUEUE_SIZE {
            self.queue.push(event);
        }
    }

    fn pop(&mut self) -> i64 {
        if self.queue.is_empty() {
            NONE
        } else {
            self.queue.remove(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(n: i64) -> Arg<'static> {
        Arg::Int(n)
    }

    /// Drawing, measuring and the board's argument checks. (One test: the
    /// screen is the program's.)
    #[test]
    fn display_draws_like_the_board() {
        let mut t = Ttgo::default();
        let version = panel().screen().version;
        t.display("fill", &[int(0xF800)]).unwrap();
        assert!(panel().screen().pixels.iter().all(|&p| p == 0xF800));
        assert!(panel().screen().version > version);

        // Clipped, as on the board: no panic off the screen
        t.display(
            "fill_rect",
            &[int(-10), int(-10), int(500), int(20), int(0x07E0)],
        )
        .unwrap();
        let screen = panel().screen();
        assert_eq!(screen.pixels[0], 0x07E0);
        assert_eq!(screen.pixels[9 * WIDTH + WIDTH - 1], 0x07E0);
        assert_eq!(screen.pixels[10 * WIDTH], 0xF800);
        drop(screen);

        t.display("pixel", &[int(5), int(100)]).unwrap();
        assert_eq!(panel().screen().pixels[100 * WIDTH + 5], 0xFFFF);
        t.display("pixel", &[int(WIDTH as i64), int(0)]).unwrap();

        // Text: the board's fonts, a background, a width back
        t.display("fill", &[int(0)]).unwrap();
        t.display(
            "text",
            &[int(0), int(0), Arg::Str("I"), int(0xFFFF), int(0x001F)],
        )
        .unwrap();
        let lit = panel().screen().pixels[..10 * WIDTH]
            .iter()
            .filter(|&&p| p == 0xFFFF)
            .count();
        assert!(lit > 5, "{lit} pixels of an I");
        assert_eq!(panel().screen().pixels[0], 0x001F);
        assert_eq!(
            t.display("text_width", &[Arg::Str("abc")]).unwrap(),
            Some(18)
        );
        assert_eq!(
            t.display("number", &[int(0), int(20), int(-42)]).unwrap(),
            Some(18)
        );
        t.display("font", &[int(3)]).unwrap();
        assert_eq!(t.display("number_width", &[int(1234)]).unwrap(), Some(40));
        assert_eq!(t.display("font_height", &[]).unwrap(), Some(20));
        assert_eq!(t.display("font", &[int(4)]), Err(Error::ValueError));

        assert_eq!(
            t.display("rgb", &[int(255), int(0), int(0)]).unwrap(),
            Some(0xF800)
        );
        assert_eq!(
            t.display("rgb", &[int(256), int(0), int(0)]),
            Err(Error::ValueError)
        );
        assert_eq!(
            t.display("circle", &[int(0), int(0), int(1 << 30)]),
            Err(Error::ValueError)
        );
        assert_eq!(t.display("fill", &[int(0x10000)]), Err(Error::ValueError));
        assert_eq!(rgb888(0xFFFF), [255, 255, 255]);
        assert_eq!(rgb888(0xF800), [255, 0, 0]);

        t.display("backlight", &[int(0)]).unwrap();
        assert!(!panel().screen().backlight);
        t.display("backlight", &[int(1)]).unwrap();
        assert!(panel().screen().backlight);
    }

    /// Presses become the board's events: short on release, long once held.
    #[test]
    fn buttons_short_and_long_presses() {
        let mut t = Ttgo::default();
        let wait = |t: &mut Ttgo| t.buttons("wait", &[int(0)]).unwrap();
        assert_eq!(wait(&mut t), Some(NONE));

        // A click, then a press let go after 0.7 s (the script was busy)
        let now = Instant::now();
        panel().push_edge_at(0, true, now);
        panel().push_edge_at(0, false, now);
        panel().push_edge_at(1, true, now);
        panel().push_edge_at(1, false, now + Duration::from_millis(700));
        assert_eq!(wait(&mut t), Some(LEFT));
        assert_eq!(wait(&mut t), Some(RIGHT_LONG));
        assert_eq!(wait(&mut t), Some(NONE));

        // Held: LEFT_LONG while still down, nothing more on release
        panel().push_edge_at(0, true, now - Duration::from_millis(LONG_MS + 10));
        assert_eq!(t.buttons("pressed", &[int(LEFT)]).unwrap(), Some(1));
        assert_eq!(t.buttons("pressed", &[int(RIGHT)]).unwrap(), Some(0));
        assert_eq!(t.buttons("get", &[]).unwrap(), Some(LEFT_LONG));
        panel().push_edge(0, false);
        assert_eq!(t.buttons("get", &[]).unwrap(), Some(NONE));
        assert_eq!(t.buttons("pressed", &[int(LEFT)]).unwrap(), Some(0));
        assert_eq!(t.buttons("pressed", &[int(3)]), Err(Error::ValueError));

        // A timeout
        let start = Instant::now();
        assert_eq!(t.buttons("wait", &[int(30)]).unwrap(), Some(NONE));
        assert!(start.elapsed() >= Duration::from_millis(30));
    }
}
