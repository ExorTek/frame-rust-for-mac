//! SVG path data (`M L H V C S Q T A Z`, both cases) as moves, lines and cubic curves.

/// A step of an outline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Move([f32; 2]),
    Line([f32; 2]),
    Curve([f32; 2], [f32; 2], [f32; 2]),
    Close,
}

struct Reader<'a> {
    rest: &'a [u8],
}

impl Reader<'_> {
    fn skip(&mut self) {
        while let [b' ' | b',' | b'\n' | b'\t' | b'\r', rest @ ..] = self.rest {
            self.rest = rest;
        }
    }

    fn command(&mut self) -> Option<u8> {
        self.skip();
        let [first, rest @ ..] = self.rest else {
            return None;
        };
        first.is_ascii_alphabetic().then(|| {
            self.rest = rest;
            *first
        })
    }

    fn number(&mut self) -> Option<f32> {
        self.skip();
        let mut end = 0;
        let mut dot = false;
        while let Some(&c) = self.rest.get(end) {
            let after_exponent = end > 0 && matches!(self.rest[end - 1], b'e' | b'E');
            match c {
                b'0'..=b'9' => {}
                b'-' | b'+' if end == 0 || after_exponent => {}
                b'.' if !dot => dot = true,
                b'e' | b'E' if end > 0 => dot = true,
                _ => break,
            }
            end += 1;
        }
        let number = std::str::from_utf8(&self.rest[..end]).ok()?.parse().ok()?;
        self.rest = &self.rest[end..];
        f32::is_finite(number).then_some(number)
    }

    /// An arc's flag, which may be written without a space after it.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let [first @ (b'0' | b'1'), rest @ ..] = self.rest else {
            return None;
        };
        self.rest = rest;
        Some(*first == b'1')
    }

    fn point(&mut self, from: [f32; 2]) -> Option<[f32; 2]> {
        Some([self.number()? + from[0], self.number()? + from[1]])
    }
}

/// Most steps one path may have.
const MAX_STEPS: usize = 4000;

/// Reads path data up to its first mistake, as browsers do.
#[must_use]
pub fn parse(data: &str) -> Vec<Step> {
    let mut steps = Vec::new();
    let _ = read(data, &mut steps);
    steps
}

fn read(data: &str, steps: &mut Vec<Step>) -> Option<()> {
    let mut reader = Reader {
        rest: data.as_bytes(),
    };
    let (mut at, mut start) = ([0.0f32; 2], [0.0f32; 2]);
    // The last control point, for the smooth curves, and whether it was a cubic's.
    let mut control: Option<([f32; 2], bool)> = None;
    let mut command = reader.command()?;
    loop {
        let relative = command.is_ascii_lowercase();
        let from = if relative { at } else { [0.0; 2] };
        let mirrored = |cubic: bool, at: [f32; 2]| match control {
            Some((c, was)) if was == cubic => [2.0 * at[0] - c[0], 2.0 * at[1] - c[1]],
            _ => at,
        };
        let mut next = None;
        match command.to_ascii_uppercase() {
            b'M' => {
                at = reader.point(from)?;
                start = at;
                steps.push(Step::Move(at));
                // Further points after a move are lines.
                command = if relative { b'l' } else { b'L' };
            }
            b'L' => {
                at = reader.point(from)?;
                steps.push(Step::Line(at));
            }
            b'H' => {
                at[0] = reader.number()? + from[0];
                steps.push(Step::Line(at));
            }
            b'V' => {
                at[1] = reader.number()? + from[1];
                steps.push(Step::Line(at));
            }
            letter @ (b'C' | b'S') => {
                let a = if letter == b'C' {
                    reader.point(from)?
                } else {
                    mirrored(true, at)
                };
                let b = reader.point(from)?;
                at = reader.point(from)?;
                steps.push(Step::Curve(a, b, at));
                next = Some((b, true));
            }
            letter @ (b'Q' | b'T') => {
                let c = if letter == b'Q' {
                    reader.point(from)?
                } else {
                    mirrored(false, at)
                };
                let to = reader.point(from)?;
                let toward = |p: [f32; 2]| {
                    [
                        p[0] + (c[0] - p[0]) * 2.0 / 3.0,
                        p[1] + (c[1] - p[1]) * 2.0 / 3.0,
                    ]
                };
                steps.push(Step::Curve(toward(at), toward(to), to));
                at = to;
                next = Some((c, false));
            }
            b'A' => {
                let radii = [reader.number()?.abs(), reader.number()?.abs()];
                let turn = reader.number()?.to_radians();
                let (large, clockwise) = (reader.flag()?, reader.flag()?);
                let to = reader.point(from)?;
                arc(steps, at, to, radii, turn, large, clockwise);
                at = to;
            }
            b'Z' => {
                steps.push(Step::Close);
                at = start;
            }
            _ => return None,
        }
        control = next;
        if steps.len() > MAX_STEPS {
            return None;
        }
        reader.skip();
        match reader.rest.first() {
            None => return Some(()),
            Some(c) if c.is_ascii_alphabetic() => command = reader.command()?,
            // `Z` takes no numbers to repeat with.
            Some(_) if command.eq_ignore_ascii_case(&b'z') => return None,
            Some(_) => {}
        }
    }
}

/// An elliptical arc as cubic curves, by the SVG specification's centre form.
fn arc(
    steps: &mut Vec<Step>,
    from: [f32; 2],
    to: [f32; 2],
    [mut rx, mut ry]: [f32; 2],
    turn: f32,
    large: bool,
    clockwise: bool,
) {
    if rx < 1e-6 || ry < 1e-6 || from == to {
        steps.push(Step::Line(to));
        return;
    }
    let (sin, cos) = turn.sin_cos();
    let (dx, dy) = ((from[0] - to[0]) / 2.0, (from[1] - to[1]) / 2.0);
    let (x, y) = (cos * dx + sin * dy, cos * dy - sin * dx);
    // Radii too small to reach are grown until they do.
    let reach = (x / rx).powi(2) + (y / ry).powi(2);
    if reach > 1.0 {
        rx *= reach.sqrt();
        ry *= reach.sqrt();
    }
    let below = (rx * y).powi(2) + (ry * x).powi(2);
    let mut away = (((rx * ry).powi(2) - below) / below).max(0.0).sqrt();
    if large == clockwise {
        away = -away;
    }
    let (cx, cy) = (away * rx * y / ry, -away * ry * x / rx);
    let middle = [
        cos * cx - sin * cy + (from[0] + to[0]) / 2.0,
        sin * cx + cos * cy + (from[1] + to[1]) / 2.0,
    ];
    let begin = ((y - cy) / ry).atan2((x - cx) / rx);
    let end = ((-y - cy) / ry).atan2((-x - cx) / rx);
    let full = std::f32::consts::TAU;
    let mut sweep = (end - begin).rem_euclid(full);
    if !clockwise {
        sweep -= full;
    }
    // A little slack: a half circle can come out a hair over pi, which must stay two pieces.
    let pieces = (sweep.abs() / std::f32::consts::FRAC_PI_2 - 1e-4)
        .ceil()
        .max(1.0);
    let step = sweep / pieces;
    let pull = 4.0 / 3.0 * (step / 4.0).tan();
    let place = |x: f32, y: f32| {
        [
            middle[0] + cos * rx * x - sin * ry * y,
            middle[1] + sin * rx * x + cos * ry * y,
        ]
    };
    for piece in 0..pieces as u32 {
        let (s0, c0) = (begin + step * piece as f32).sin_cos();
        let (s1, c1) = (begin + step * (piece + 1) as f32).sin_cos();
        steps.push(Step::Curve(
            place(c0 - pull * s0, s0 + pull * c0),
            place(c1 + pull * s1, s1 - pull * c1),
            place(c1, s1),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_is_read_as_browsers_read_it() {
        assert_eq!(
            parse("m2,3 4 0v-1.5.5H0z"),
            [
                Step::Move([2.0, 3.0]),
                Step::Line([6.0, 3.0]),
                Step::Line([6.0, 1.5]),
                Step::Line([6.0, 2.0]),
                Step::Line([0.0, 2.0]),
                Step::Close
            ]
        );
        // Up to the mistake, and no panic on rubbish.
        assert_eq!(parse("M1 1 L 5 x").len(), 1);
        assert!(parse("hello").is_empty());
        assert!(parse("").is_empty());
    }

    #[test]
    fn a_half_circle_passes_its_top() {
        let steps = parse("M0 0A5 5 0 0110 0");
        assert_eq!(steps.len(), 3, "two quarter curves after the move");
        let Step::Curve(_, _, top) = steps[1] else {
            panic!()
        };
        assert!(
            (top[0] - 5.0).abs() < 0.01 && (top[1] + 5.0).abs() < 0.01,
            "{top:?}"
        );
    }
}
