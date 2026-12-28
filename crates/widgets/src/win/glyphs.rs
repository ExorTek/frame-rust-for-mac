//! The dots of the `matrix` element: a 5x7 font, and small pictures named `@sun`, `@rain`, ...
//! In the font each row is five bits, the left dot highest.

/// Rows of `c`, top to bottom; blank for what the font does not have.
#[must_use]
pub fn rows(c: char) -> [u8; 7] {
    match c.to_ascii_uppercase() {
        '0' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0A],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x11, 0x0A, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        '-' | '–' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '°' => [0x0C, 0x12, 0x12, 0x0C, 0x00, 0x00, 0x00],
        '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
        '/' => [0x00, 0x01, 0x02, 0x04, 0x08, 0x10, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        _ => [0; 7],
    }
}

/// Small pictures, `#` being a lit dot.
const PICTURES: &[(&str, &[&str])] = &[
    (
        "sun",
        &[
            ".....#.....",
            ".#.......#.",
            "....###....",
            "...#####...",
            "#..#####..#",
            "...#####...",
            "....###....",
            ".#.......#.",
            ".....#.....",
        ],
    ),
    (
        "moon",
        &[
            "....####...",
            "..####.....",
            ".####......",
            ".###.......",
            ".###.......",
            ".####......",
            "..#####..#.",
            "...#######.",
            ".....###...",
        ],
    ),
    (
        "partly",
        &[
            ".......#...",
            "....#.....#",
            "......###..",
            "...#######.",
            "..#####.##.",
            ".#########.",
            "###########",
            "###########",
            ".#########.",
        ],
    ),
    (
        "cloudy",
        &[
            "...........",
            "....###....",
            "...#####...",
            "..#######..",
            ".#########.",
            "###########",
            "###########",
            ".#########.",
            "...........",
        ],
    ),
    (
        "fog",
        &[
            "...........",
            ".########..",
            "...........",
            "..#########",
            "...........",
            "#########..",
            "...........",
            "..########.",
            "...........",
        ],
    ),
    (
        "rain",
        &[
            "....###....",
            "..######...",
            ".#########.",
            "###########",
            ".#########.",
            "...........",
            ".#..#..#...",
            "...........",
            "..#..#..#..",
        ],
    ),
    (
        "snow",
        &[
            "....###....",
            "..######...",
            ".#########.",
            "###########",
            ".#########.",
            "...........",
            ".#...#...#.",
            "...#...#...",
            ".#...#...#.",
        ],
    ),
    (
        "storm",
        &[
            "....###....",
            "..######...",
            ".#########.",
            "###########",
            ".###..####.",
            "....##.....",
            "...####....",
            ".....#.....",
            "....#......",
        ],
    ),
    (
        "heart",
        &[
            "...........",
            "..##...##..",
            ".####.####.",
            ".#########.",
            ".#########.",
            "..#######..",
            "...#####...",
            "....###....",
            ".....#.....",
        ],
    ),
];

/// The dots of `text` as (column, row, lit), with the number of columns and rows.
#[must_use]
pub fn dots(text: &str) -> (Vec<(usize, usize, bool)>, usize, usize) {
    if let Some(name) = text.strip_prefix('@') {
        let Some((_, picture)) = PICTURES.iter().find(|(known, _)| *known == name) else {
            return (Vec::new(), 0, 0);
        };
        let columns = picture.first().map_or(0, |row| row.len());
        let dots = picture
            .iter()
            .enumerate()
            .flat_map(|(row, line)| {
                line.bytes()
                    .enumerate()
                    .map(move |(column, dot)| (column, row, dot == b'#'))
            })
            .collect();
        return (dots, columns, picture.len());
    }
    // A character is 5 dots wide with one between characters, and 7 high.
    let dots: Vec<_> = text
        .chars()
        .enumerate()
        .flat_map(|(i, c)| {
            rows(c)
                .into_iter()
                .enumerate()
                .flat_map(move |(row, bits)| {
                    (0..5).map(move |column| (i * 6 + column, row, bits & (0x10 >> column) != 0))
                })
        })
        .collect();
    let columns = (text.chars().count() * 6).saturating_sub(1);
    (dots, columns, 7)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_pictures_become_dots() {
        let (digits, columns, rows) = dots("10");
        assert_eq!((columns, rows), (11, 7));
        assert!(digits.iter().any(|&(c, _, lit)| lit && c > 5));
        assert_eq!(dots("").1, 0);
        assert_eq!(dots("@nothing").1, 0);
        for (name, picture) in PICTURES {
            assert!(picture.iter().all(|row| row.len() == 11), "{name}");
            assert_eq!(picture.len(), 9, "{name}");
        }
    }
}
