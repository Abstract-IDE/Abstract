//! Finding colours in a line. No Neovim here.

use std::ops::Range;

use crate::names;

/// A colour, and how much of it covers what is behind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    /// `0xRRGGBB`
    pub rgb: u32,
    /// 0 (nothing) to 1 (all).
    pub alpha: f32,
}

impl Color {
    fn new(r: f32, g: f32, b: f32, alpha: f32) -> Self {
        let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
        Self { rgb: byte(r) << 16 | byte(g) << 8 | byte(b), alpha: alpha.clamp(0., 1.) }
    }

    /// As it looks on `behind`.
    pub fn over(self, behind: u32) -> u32 {
        [16, 8, 0].into_iter().fold(0, |rgb, shift| {
            let part = |c: u32| (c >> shift & 0xff) as f32;
            rgb | ((part(self.rgb) * self.alpha + part(behind) * (1. - self.alpha)).round() as u32) << shift
        })
    }
}

/// Black or white, whichever reads better on `rgb`.
pub fn text_on(rgb: u32) -> u32 {
    let linear = |shift: u32| to_linear((rgb >> shift & 0xff) as f32 / 255.);
    let luminance = 0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0);
    // Where the contrast with both is the same (WCAG).
    if luminance > 0.179 { 0x000000 } else { 0xffffff }
}

/// What to look for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Formats {
    /// `#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA`.
    pub hex: bool,
    /// Also short ones of digits alone, `#123`.
    pub numbers: bool,
    /// `0xAARRGGBB`.
    pub argb: bool,
    /// `rgb()`, `hsl()`, `hwb()`, `oklch()`.
    pub functions: bool,
    /// `red`.
    pub names: bool,
}

/// The colours in `line`, and where they are (bytes).
pub fn find(line: &str, formats: Formats) -> Vec<(Range<usize>, Color)> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < line.len() {
        let rest = &line[at..];
        let len = match rest.as_bytes()[0] {
            b'#' => {
                let digits = word(&rest[1..]);
                let number = digits.len() < 6 && digits.bytes().all(|b| b.is_ascii_digit());
                let color = hex(digits).filter(|_| {
                    // Not in an address (`page#fff`) or an entity (`&#123;`).
                    formats.hex
                        && (formats.numbers || !number)
                        && !line[..at].ends_with(|c: char| is_word(c) || c == '&')
                });
                if let Some(color) = color {
                    found.push((at..at + 1 + digits.len(), color));
                }
                1 + digits.len()
            },
            _ => match word(rest) {
                "" => rest.chars().next().map_or(1, char::len_utf8),
                name => {
                    let (len, color) = named(line, at, name, formats);
                    if let Some(color) = color {
                        found.push((at..at + len, color));
                    }
                    len
                },
            },
        };
        at += len;
    }
    found
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// The word `s` starts with.
fn word(s: &str) -> &str {
    &s[..s.find(|c| !is_word(c)).unwrap_or(s.len())]
}

/// The colour that starts with the word `name` at `at`, and how much of the
/// line was read.
fn named(line: &str, at: usize, name: &str, formats: Formats) -> (usize, Option<Color>) {
    if formats.argb
        && let Some(digits) = name.strip_prefix("0x").filter(|d| d.len() == 8)
        && let Ok(argb) = u32::from_str_radix(digits, 16)
    {
        return (name.len(), Some(Color { rgb: argb & 0xff_ffff, alpha: (argb >> 24) as f32 / 255. }));
    }
    let rest = &line[at + name.len()..];
    if let Some(args) = rest.strip_prefix('(') {
        let color = (|| {
            let args = &args[..args.find(')')?];
            Some((name.len() + args.len() + 2, function(name, args)?))
        })();
        return match color {
            Some((len, color)) if formats.functions => (len, Some(color)),
            // `var(--red)`, `f(red)`: what is in it is read next.
            _ => (name.len(), None),
        };
    }
    // Not `.red`, `$red`, `@red`, `--red` (one word), `red:`.
    let is_value = formats.names && !line[..at].ends_with(['.', '$', '@', '%']) && !rest.starts_with(':');
    let color = is_value.then(|| names::get(name)).flatten();
    (name.len(), color.map(|rgb| Color { rgb, alpha: 1. }))
}

/// `RGB`, `RGBA`, `RRGGBB`, `RRGGBBAA`.
fn hex(digits: &str) -> Option<Color> {
    // `from_str_radix` takes a sign.
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok()?;
    // Each digit twice.
    let double = |v: u32, n: u32| (0..n).fold(0, |all, i| all | ((v >> (4 * i) & 0xf) * 0x11) << (8 * i));
    let with_alpha = |v: u32| Color { rgb: v >> 8, alpha: (v & 0xff) as f32 / 255. };
    match digits.len() {
        3 => Some(Color { rgb: double(value, 3), alpha: 1. }),
        4 => Some(with_alpha(double(value, 4))),
        6 => Some(Color { rgb: value, alpha: 1. }),
        8 => Some(with_alpha(value)),
        _ => None,
    }
}

/// A number, and its unit.
#[derive(Clone, Copy)]
struct Number<'a>(f32, &'a str);

impl Number<'_> {
    fn parse(s: &str) -> Option<Number<'_>> {
        if s.eq_ignore_ascii_case("none") {
            return Some(Number(0., ""));
        }
        let end = s.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))).unwrap_or(s.len());
        Some(Number(s[..end].parse().ok()?, &s[end..]))
    }

    /// As a part: `whole` is all of it, `100%` is `percent`.
    fn part(self, whole: f32, percent: f32) -> Option<f32> {
        match self.1 {
            "" => Some(self.0 / whole),
            "%" => Some(self.0 / 100. * percent),
            _ => None,
        }
    }

    /// As an angle, in turns from 0 to 1.
    fn hue(self) -> Option<f32> {
        let turns = match self.1 {
            "" | "deg" => self.0 / 360.,
            "turn" => self.0,
            "rad" => self.0 / std::f32::consts::TAU,
            "grad" => self.0 / 400.,
            _ => return None,
        };
        Some(turns.rem_euclid(1.))
    }
}

/// `rgb(1, 2, 3)`, `rgb(1 2 3 / 50%)`, and the others alike.
fn function(name: &str, args: &str) -> Option<Color> {
    let name = name.to_ascii_lowercase();
    if !matches!(name.as_str(), "rgb" | "rgba" | "hsl" | "hsla" | "hwb" | "oklch") {
        return None;
    }
    let args = args
        .split([',', ' ', '\t', '/'])
        .filter(|a| !a.is_empty())
        .map(Number::parse)
        .collect::<Option<Vec<_>>>()?;
    let (&[a, b, c], alpha) = (args.first_chunk::<3>()?, args.get(3));
    if args.len() > 4 {
        return None;
    }
    let alpha = alpha.map_or(Some(1.), |a| a.part(1., 1.))?;
    let (r, g, b) = match name.as_str() {
        "rgb" | "rgba" => (a.part(255., 1.)?, b.part(255., 1.)?, c.part(255., 1.)?),
        // Without `%`, the same.
        "hsl" | "hsla" => hsl(a.hue()?, b.part(100., 1.)?, c.part(100., 1.)?),
        "hwb" => hwb(a.hue()?, b.part(100., 1.)?, c.part(100., 1.)?),
        _ => oklch(a.part(1., 1.)?, b.part(1., 0.4)?, c.hue()?),
    };
    Some(Color::new(r, g, b, alpha))
}

fn hsl(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let (s, l) = (s.clamp(0., 1.), l.clamp(0., 1.));
    let a = s * l.min(1. - l);
    let part = |n: f32| {
        let k = (n + h * 12.) % 12.;
        l - a * (k - 3.).min(9. - k).clamp(-1., 1.)
    };
    (part(0.), part(8.), part(4.))
}

fn hwb(h: f32, w: f32, b: f32) -> (f32, f32, f32) {
    let (w, b) = (w.max(0.), b.max(0.));
    if w + b >= 1. {
        let gray = w / (w + b);
        return (gray, gray, gray);
    }
    let (r, g, blue) = hsl(h, 1., 0.5);
    let part = |c: f32| c * (1. - w - b) + w;
    (part(r), part(g), part(blue))
}

fn oklch(l: f32, c: f32, h: f32) -> (f32, f32, f32) {
    let (sin, cos) = (h * std::f32::consts::TAU).sin_cos();
    let (a, b) = (c * cos, c * sin);
    // https://bottosson.github.io/posts/oklab/
    let cube = |v: f32| v * v * v;
    let x = cube(l + 0.396_337_78 * a + 0.215_803_76 * b);
    let y = cube(l - 0.105_561_346 * a - 0.063_854_17 * b);
    let z = cube(l - 0.089_484_18 * a - 1.291_485_5 * b);
    (
        from_linear(4.076_741_7 * x - 3.307_711_6 * y + 0.230_969_94 * z),
        from_linear(-1.268_438 * x + 2.609_757_4 * y - 0.341_319_4 * z),
        from_linear(-0.004_196_086_3 * x - 0.703_418_6 * y + 1.707_614_7 * z),
    )
}

fn from_linear(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1. / 2.4) - 0.055 }
}

fn to_linear(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Formats = Formats { hex: true, numbers: true, argb: true, functions: true, names: true };

    /// `text=rrggbb`, with `/alpha` when it isn't 1.
    fn show(line: &str, formats: Formats) -> Vec<String> {
        let one = |(r, c): (Range<usize>, Color)| {
            let alpha = if c.alpha < 1. { format!("/{:.1}", c.alpha) } else { String::new() };
            format!("{}={:06x}{alpha}", &line[r], c.rgb)
        };
        find(line, formats).into_iter().map(one).collect()
    }

    fn all(line: &str) -> Vec<String> {
        show(line, ALL)
    }

    #[test]
    fn hexadecimal() {
        assert_eq!(all("é #fff, #F80c;#ff8800"), ["#fff=ffffff", "#F80c=ff8800/0.8", "#ff8800=ff8800"]);
        assert_eq!(all("#ff880080 0x80FF8800"), ["#ff880080=ff8800/0.5", "0x80FF8800=ff8800/0.5"]);
        for none in ["#ff", "#fffff", "#ffg", "#fff-x", "#fff_", "a#fff", "&#123;", "0xff8800", "0x+0000000", "#", "##"]
        {
            assert!(all(none).is_empty(), "{none}");
        }
        let prose = Formats { numbers: false, ..ALL };
        assert_eq!(show("#123 #1234 #12a #123456", prose), ["#12a=1122aa", "#123456=123456"]);
    }

    #[test]
    fn functions() {
        assert_eq!(all("rgb(255, 136, 0)"), ["rgb(255, 136, 0)=ff8800"]);
        assert_eq!(all("RGBA(100% 0% 0% / 50%)"), ["RGBA(100% 0% 0% / 50%)=ff0000/0.5"]);
        assert_eq!(all("rgb(300,-5,none)"), ["rgb(300,-5,none)=ff0000"]);
        assert_eq!(all("hsl(120, 100%, 25%)"), ["hsl(120, 100%, 25%)=008000"]);
        assert_eq!(all("hsla(0.5turn 100% 50% / .1)"), ["hsla(0.5turn 100% 50% / .1)=00ffff/0.1"]);
        assert_eq!(all("hsl(-120deg 100 50)"), ["hsl(-120deg 100 50)=0000ff"]);
        assert_eq!(all("hwb(0 20% 20%)"), ["hwb(0 20% 20%)=cc3333"]);
        assert_eq!(all("hwb(9 80% 80%)"), ["hwb(9 80% 80%)=808080"]);
        // As browsers have it.
        assert_eq!(all("oklch(62.8% 0.2577 29.23)"), ["oklch(62.8% 0.2577 29.23)=ff0000"]);
        assert_eq!(all("oklch(1 0 0)"), ["oklch(1 0 0)=ffffff"]);
        for none in ["rgb(1, 2)", "rgb(1 2 3 4 5)", "rgb(a, b, c)", "rgb(1 2 3", "xrgb(1 2 3)", "rgb(1px 2 3)", "rgb()"]
        {
            assert!(all(none).is_empty(), "{none}");
        }
        assert_eq!(all("f(rgb(1 2 3), #fff)"), ["rgb(1 2 3)=010203", "#fff=ffffff"]);
    }

    #[test]
    fn names_of_colours() {
        assert_eq!(all("color: red, Tomato;"), ["red=ff0000", "Tomato=ff6347"]);
        for none in [".red {", "--red: 1", "$red", "dark-red", "redder", "red: x", "red()"] {
            assert!(all(none).is_empty(), "{none}");
        }
        assert!(show("red", Formats { names: false, ..ALL }).is_empty());
    }

    #[test]
    fn on_what_is_behind() {
        assert_eq!(Color { rgb: 0xffffff, alpha: 0.5 }.over(0x000000), 0x808080);
        assert_eq!(Color { rgb: 0x123456, alpha: 1. }.over(0xffffff), 0x123456);
        assert_eq!(Color { rgb: 0x123456, alpha: 0. }.over(0xfedcba), 0xfedcba);
        assert_eq!([0xffffff, 0xffff00, 0x0000ff, 0x000000, 0xff0000].map(text_on), [0, 0, 0xffffff, 0xffffff, 0]);
    }
}
