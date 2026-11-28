//! The `vga` module's canvas and drawing functions on a framebuffer in RAM,
//! run from Python through the interpreter (as a board would).
#![cfg(feature = "vga")]

use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};
use micropython_port::vga::{self, Canvas, Pen};
use micropython_rs::{Arg, Error, HardwareBridge, HwFn, Interpreter, Module, Output};

const W: usize = 320;
const H: usize = 240;

const MODULE: Module = Module {
    name: "vga",
    doc: "",
    functions: micropython_port::vga_functions!(HwFn::new("raw", "x, y", "the pixel byte")),
    constants: micropython_port::vga_constants!(("WIDTH", W as i64), ("HEIGHT", H as i64)),
};

struct Bridge {
    fb: Vec<u8>,
    pen: Pen,
}

impl HardwareBridge for Bridge {
    fn call_args(&mut self, _name: &str, _args: &[Arg<'_>]) -> Result<Option<i64>, Error> {
        Err(Error::UnknownIdentifier)
    }
    fn call_module(
        &mut self,
        module: &str,
        name: &str,
        args: &[Arg<'_>],
    ) -> Result<Option<i64>, Error> {
        assert_eq!(module, "vga");
        if name == "raw" {
            let (x, y) = (args[0].int()? as usize, args[1].int()? as usize);
            return Ok(Some(self.fb[y * W + (x ^ 2)] as i64));
        }
        let mut canvas = Canvas::new(&mut self.fb, W, H, 2);
        vga::call(&mut canvas, &mut self.pen, name, args)
    }
    fn call_module_bytes(
        &mut self,
        _module: &str,
        name: &str,
        args: &[Arg<'_>],
        out: &mut [u8],
    ) -> Result<usize, Error> {
        let canvas = Canvas::new(&mut self.fb, W, H, 2);
        vga::call_bytes(&canvas, name, args, out)
    }
    fn functions(&self) -> &[HwFn] {
        &[]
    }
    fn modules(&self) -> &[Module] {
        &[MODULE]
    }
}

struct Text(String);

impl Output for Text {
    fn write_str(&mut self, s: &str) {
        self.0.push_str(s);
    }
}

fn run_bridge(script: &str) -> (Result<String, String>, Vec<u8>) {
    let mut out = Text(String::new());
    let mut bridge = Bridge {
        fb: vec![vga::SYNC_IDLE; W * H],
        pen: Pen::new(),
    };
    let mut heap = vec![0u8; 64 * 1024];
    let mut table = vec![micropython_rs::heap::HeapEntry::FREE; 2048];
    let mut vm = Interpreter::with_hardware(&mut out, &mut bridge)
        .with_heap(&mut heap)
        .with_heap_table(&mut table);
    let result = vm.eval(script);
    let mut message = Text(String::new());
    if let Err(err) = result {
        vm.write_exception(err, &mut message);
    }
    let _ = vm;
    let r = if message.0.is_empty() {
        Ok(out.0)
    } else {
        Err(message.0)
    };
    (r, bridge.fb)
}

fn run(script: &str) -> String {
    run_bridge(&format!("import vga\n{script}"))
        .0
        .unwrap_or_else(|e| panic!("{}", e))
}

#[test]
fn encoding_rgb222_with_idle_syncs() {
    assert_eq!(vga::encode(Rgb565::BLACK), 0xC0);
    assert_eq!(vga::encode(Rgb565::WHITE), 0xFF);
    assert_eq!(vga::encode(vga::color(0xF800)), 0xC3); // red: bits 0-1
    assert_eq!(vga::encode(vga::color(0x07E0)), 0xCC); // green: bits 2-3
    assert_eq!(vga::encode(vga::color(0x001F)), 0xF0); // blue: bits 4-5
                                                       // 64 colours, each decoding to itself
    let mut seen = std::collections::HashSet::new();
    for v in 0..=0xFFFFu16 {
        let b = vga::encode(vga::color(v));
        assert_eq!(b & 0xC0, 0xC0);
        assert_eq!(vga::encode(vga::decode(b)), b);
        seen.insert(b);
    }
    assert_eq!(seen.len(), 64);
}

#[test]
fn columns_are_swapped_in_16_bit_halves() {
    let mut fb = vec![0u8; 8 * 2];
    let mut c = Canvas::new(&mut fb, 8, 2, 2);
    c.put(0, 0, 0xFF);
    c.put(5, 1, 0xF0);
    assert_eq!(c.get(0, 0), Some(Rgb565::WHITE));
    assert_eq!(fb[2], 0xFF); // column 0 at byte 2
    assert_eq!(fb[8 + 7], 0xF0); // row 1, column 5 at byte 7
}

#[test]
fn fills_match_a_pixel_by_pixel_model() {
    let mut fb = vec![0xC0u8; W * H];
    let mut model = vec![0xC0u8; W * H];
    let mut seed = 12345u32;
    let mut rnd = |n: i32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (seed >> 8) as i32 % n
    };
    for _ in 0..200 {
        let (x, y, w, h) = (
            rnd(400) - 40,
            rnd(300) - 30,
            rnd(120) as u32,
            rnd(90) as u32,
        );
        let c = vga::color(rnd(0x10000) as u16);
        Rectangle::new(Point::new(x, y), Size::new(w, h))
            .into_styled(PrimitiveStyle::with_fill(c))
            .draw(&mut Canvas::new(&mut fb, W, H, 2))
            .unwrap();
        for yy in y.max(0)..(y + h as i32).min(H as i32) {
            for xx in x.max(0)..(x + w as i32).min(W as i32) {
                model[yy as usize * W + (xx as usize ^ 2)] = vga::encode(c);
            }
        }
    }
    assert_eq!(fb, model);
}

#[test]
fn shapes_text_and_pixels_from_python() {
    let out = run(
        "vga.fill(vga.BLUE)\nvga.fill_rect(10, 10, 20, 5, vga.RED)\n\
         print(vga.get_pixel(10, 10) == vga.RED, vga.get_pixel(29, 14) == vga.RED, vga.get_pixel(30, 10) == vga.BLUE)\n\
         print(vga.raw(10, 10), vga.raw(0, 0), vga.get_pixel(-1, 0), vga.get_pixel(320, 0))\n\
         vga.line(0, 100, 319, 100, vga.WHITE)\nprint(all(vga.get_pixel(x, 100) == vga.WHITE for x in range(0, 320, 7)))\n\
         vga.circle(160, 120, 30, vga.YELLOW)\nprint(vga.get_pixel(190, 120) == vga.YELLOW, vga.get_pixel(160, 120) == vga.BLUE)\n\
         vga.fill_circle(160, 120, 10, vga.GREEN)\nprint(vga.get_pixel(160, 120) == vga.GREEN)\n\
         vga.fill_triangle(0, 200, 40, 200, 0, 239, vga.CYAN)\nprint(vga.get_pixel(5, 205) == vga.CYAN)\n\
         vga.pixel(-5, -5); vga.fill_rect(300, 220, 100, 100); vga.circle(-100, -100, 50)\nprint('clipped ok')",
    );
    assert_eq!(
        out,
        "True True True\n195 240 -1 -1\nTrue\nTrue True\nTrue\nTrue\nclipped ok\n"
    );
}

#[test]
fn text_fonts_and_numbers() {
    let out = run(
        "vga.fill(0)\nprint(vga.font_height(), vga.text_width('abcd'))\n\
         vga.text(0, 0, 'H', vga.WHITE)\nn = 0\nfor y in range(10):\n    for x in range(6):\n        if vga.get_pixel(x, y) == vga.WHITE:\n            n += 1\nprint(n > 5)\n\
         vga.font(2); print(vga.font_height(), vga.text_width('ab'))\n\
         vga.font(3); print(vga.font_height(), vga.number_width(-1234))\n\
         print(vga.number(0, 50, 2026, vga.WHITE))\n\
         vga.font(1); vga.fill(vga.RED); vga.text(0, 0, 'x', vga.WHITE, -1)\nprint(vga.get_pixel(5, 9) == vga.RED)\n\
         vga.text(0, 20, 'x', vga.WHITE)\nprint(vga.get_pixel(5, 29) == vga.BLACK)",
    );
    // 6x10, 8x13, 10x20; a transparent background keeps the red, the default is black
    assert_eq!(out, "10 24\nTrue\n13 16\n20 50\n40\nTrue\nTrue\n");
}

#[test]
fn scroll_blit_and_rgb() {
    let out = run(
        "vga.fill(0)\nvga.hline(0, 10, 320, vga.WHITE)\nvga.scroll(4)\n\
         print(vga.get_pixel(0, 6) == vga.WHITE, vga.get_pixel(0, 10) == vga.BLACK)\n\
         vga.scroll(-6, vga.RED)\nprint(vga.get_pixel(0, 12) == vga.WHITE, vga.get_pixel(0, 0) == vga.RED)\n\
         vga.blit(100, 100, 2, 1, b'\\xf8\\x00\\x07\\xe0')\nprint(vga.get_pixel(100, 100) == vga.RED, vga.get_pixel(101, 100) == vga.GREEN)\n\
         print(vga.rgb(255, 0, 0) == vga.RED, vga.rgb(0, 0, 255) == vga.BLUE, vga.WIDTH, vga.HEIGHT)",
    );
    assert_eq!(out, "True True\nTrue True\nTrue True\nTrue True 320 240\n");
}

#[test]
fn bad_arguments() {
    for script in [
        "vga.fill(70000)",
        "vga.circle(0, 0, 10 ** 9)",
        "vga.font(4)",
        "vga.blit(0, 0, 10, 10, b'12')",
        "vga.rgb(256, 0, 0)",
    ] {
        let (r, _) = run_bridge(&format!("import vga\n{script}"));
        let err = r.unwrap_err();
        assert!(err.contains("ValueError"), "{script}: {err}");
    }
}

#[test]
fn rows_for_screenshots() {
    let out = run(
        "vga.fill(0)\nvga.pixel(0, 5, vga.RED)\nvga.pixel(3, 5, vga.BLUE)\nvga.pixel(319, 5, vga.WHITE)\n\
         r = vga.row(5)\nprint(len(r), r[0], r[1], r[3], r[319])",
    );
    // Left to right (unswapped), RGB222 without the sync bits
    assert_eq!(out, "320 3 0 48 63\n");
    let (r, _) = run_bridge("import vga\nvga.row(240)");
    assert!(r.unwrap_err().contains("ValueError"));
}

#[test]
fn lines_in_every_direction() {
    let out = run(
        "vga.fill(0)\nvga.line(10, 10, 50, 30, vga.WHITE)\nvga.line(100, 100, 100, 150, vga.RED)\n\
         vga.line(300, 10, 200, 200, vga.GREEN)\n\
         print(vga.get_pixel(10, 10) == vga.WHITE, vga.get_pixel(50, 30) == vga.WHITE, vga.get_pixel(100, 120) == vga.RED, vga.get_pixel(300, 10) == vga.GREEN)",
    );
    assert_eq!(out, "True True True True\n");
}
