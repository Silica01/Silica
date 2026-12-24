//! A panel described rather than drawn: shapes and text the Metal bridge
//! draws with the Mac's own type (tools/metal/bridge/panel-draw.h, which
//! lists the commands). Lengths are points, one pixel of a drawable 1080
//! high; colours are `0xRRGGBBAA`.

use std::fmt::Write;

/// How a text is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Face {
    Regular = 0,
    Semibold = 1,
    /// Heavy and condensed, as the launcher's headings.
    Poster = 2,
}

/// Where a line stands in its width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left = 0,
    Centre = 1,
    Right = 2,
}

/// A size, a face and a colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ink {
    pub size: f32,
    pub face: Face,
    pub colour: u32,
}

/// Where a chip or a label starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Start {
    At(f32),
    /// This far right of the last chip or label.
    After(f32),
}

impl Start {
    fn number(self) -> f32 {
        match self {
            Start::At(x) => x,
            Start::After(gap) => -gap,
        }
    }
}

/// A rectangle: x, y, width, height.
pub type Box4 = (f32, f32, f32, f32);

#[derive(Debug, Clone, PartialEq)]
pub struct Canvas {
    pub width: f32,
    pub height: f32,
    commands: String,
}

/// Text as one line of a command.
fn flat(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

impl Canvas {
    pub fn new(width: f32, height: f32) -> Canvas {
        Canvas { width, height, commands: String::new() }
    }

    /// The commands as the bridge reads them.
    pub fn commands(&self) -> &str {
        &self.commands
    }

    fn put(&mut self, command: std::fmt::Arguments) {
        // Writing to a string does not fail.
        let _ = self.commands.write_fmt(command);
        self.commands.push('\n');
    }

    /// Moves the origin of what follows.
    pub fn origin(&mut self, x: f32, y: f32) {
        self.put(format_args!("O {x} {y}"));
    }

    pub fn shadow(&mut self, (x, y, w, h): Box4, radius: f32, colour: u32, blur: f32) {
        self.put(format_args!("H {x} {y} {w} {h} {radius} {colour:08x} {blur}"));
    }

    /// Cuts what follows to a rounded rectangle, until [`Canvas::unclip`].
    pub fn clip(&mut self, (x, y, w, h): Box4, radius: f32) {
        self.put(format_args!("C {x} {y} {w} {h} {radius}"));
    }

    pub fn unclip(&mut self) {
        self.put(format_args!("U"));
    }

    pub fn rect(&mut self, at: Box4, radius: f32, colour: u32) {
        self.gradient(at, radius, colour, colour);
    }

    /// A rounded rectangle from `top`'s colour to `bottom`'s.
    pub fn gradient(&mut self, (x, y, w, h): Box4, radius: f32, top: u32, bottom: u32) {
        self.put(format_args!("R {x} {y} {w} {h} {radius} {top:08x} {bottom:08x}"));
    }

    /// A polygon of 3 to 12 corners from `top`'s colour to `bottom`'s.
    pub fn polygon(&mut self, corners: &[(f32, f32)], top: u32, bottom: u32) {
        let mut line = format!("P {top:08x} {bottom:08x} {}", corners.len());
        for (x, y) in corners {
            let _ = write!(line, " {x} {y}");
        }
        self.put(format_args!("{line}"));
    }

    /// One line, its baseline at `y`, cut to `width`.
    pub fn text(&mut self, (x, y): (f32, f32), width: f32, ink: Ink, align: Align, text: &str) {
        let Ink { size, face, colour } = ink;
        self.put(format_args!("T {x} {y} {width} {size} {} {} {colour:08x}|{}", face as u8, align as u8, flat(text)));
    }

    /// Text over at most `lines` lines, `lead` apart, the first one's
    /// baseline at `y`.
    pub fn wrapped(&mut self, (x, y): (f32, f32), width: f32, ink: Ink, lead: f32, lines: u8, text: &str) {
        let Ink { size, face, colour } = ink;
        self.put(format_args!("W {x} {y} {width} {size} {} {lead} {lines} {colour:08x}|{}", face as u8, flat(text)));
    }

    /// A chip of colour `back`, as wide as its text needs, `y` its top.
    pub fn chip(&mut self, x: Start, y: f32, height: f32, ink: Ink, back: u32, text: &str) {
        let Ink { size, face, colour } = ink;
        self.put(format_args!("K {} {y} {height} {size} {} {back:08x} {colour:08x}|{}", x.number(), face as u8, flat(text)));
    }

    /// A label in a row of chips, its baseline at `y`.
    pub fn label(&mut self, x: Start, y: f32, ink: Ink, text: &str) {
        let Ink { size, face, colour } = ink;
        self.put(format_args!("L {} {y} {size} {} {colour:08x}|{}", x.number(), face as u8, flat(text)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_one_line_whatever_its_text() {
        let mut c = Canvas::new(10.0, 10.0);
        let ink = Ink { size: 12.0, face: Face::Poster, colour: 0xFF00_80FF };
        c.text((1.0, 2.5), 8.0, ink, Align::Right, "a\nb|c");
        c.chip(Start::After(6.0), 1.0, 20.0, ink, 0x0000_00FF, "F10");
        assert_eq!(c.commands(), "T 1 2.5 8 12 2 2 ff0080ff|a b|c\nK -6 1 20 12 2 000000ff ff0080ff|F10\n");
    }
}
