//! Whether a wallpaper has sound of its own, for the library's filter **With Sound**. The answer
//! comes from the list of files in a scene's package and from the tables of a video; nothing is
//! decoded, and only a few kilobytes of each wallpaper are read.

use std::fs;
use std::io::{BufReader, ErrorKind, Read, Result, Seek, SeekFrom};
use std::path::Path;

use crate::files::open_file;
use crate::{
    StreamManifest, VIDEO_EXTENSIONS, WallpaperProject, WallpaperType, is_inside_relative,
    is_stream_wallpaper_dir,
};

/// Sound files of scenes and web pages.
const SOUND_EXTENSIONS: &[&str] = &["mp3", "ogg", "wav", "flac", "m4a", "aac", "opus"];
/// Most files looked at in the folder of one web page or program.
const MAX_FILES: usize = 20_000;
/// The limits of the player's package reader.
const MAX_PACKAGE_NAME: u32 = 4096;
const MAX_PACKAGE_ENTRIES: u32 = 250_000;
/// A WebM, MKV, AVI or WMV names its streams within this much of its start.
const HEADER_BYTES: u64 = 64 * 1024;
/// Largest `moov` table of an MP4 or MOV: enough for a video of many hours.
const MAX_MOOV_BYTES: u64 = 32 * 1024 * 1024;
/// Most boxes before the `moov` table.
const MAX_BOXES: usize = 64;
/// How many places of a sound track are compared, and how many bytes at each.
const PROBES: usize = 64;
const PROBE_BYTES: u32 = 32;

/// Whether the wallpaper at `path`, its folder or a single file, has sound of its own. Reacting to
/// what the computer plays does not count, nor does a video's sound track with nothing on it.
#[must_use]
pub fn has_sound(path: &Path) -> bool {
    if !path.is_dir() {
        return extension_in(path, VIDEO_EXTENSIONS) && video_has_sound(path);
    }
    let Some(project) = WallpaperProject::load_or_infer_from_dir(path) else {
        return false;
    };
    if project.wallpaper_type() != WallpaperType::Preset {
        return folder_has_sound(path, &project);
    }
    // A preset plays another wallpaper, which lies beside it.
    let Some(id) = project.preset_target().filter(|id| is_inside_relative(id)) else {
        return false;
    };
    let base = path.with_file_name(id);
    WallpaperProject::load_or_infer_from_dir(&base)
        .is_some_and(|project| folder_has_sound(&base, &project))
}

fn folder_has_sound(dir: &Path, project: &WallpaperProject) -> bool {
    if is_stream_wallpaper_dir(dir) {
        return StreamManifest::load_from_dir(dir).is_ok_and(|stream| stream.include_audio);
    }
    match project.wallpaper_type() {
        WallpaperType::Scene => scene_has_sound(dir),
        WallpaperType::Video => {
            let file = project.file.trim();
            is_inside_relative(file) && video_has_sound(&dir.join(file))
        }
        WallpaperType::Web | WallpaperType::Application => holds_sound_file(dir),
        _ => false,
    }
}

/// A scene keeps its sounds in its package or, while it is being made, in the folder `sounds`.
fn scene_has_sound(dir: &Path) -> bool {
    let packages = fs::read_dir(dir).into_iter().flatten().flatten();
    packages
        .map(|entry| entry.path())
        .any(|path| extension_in(&path, &["pkg"]) && package_has_sound(&path).unwrap_or(false))
        || holds_sound_file(&dir.join("sounds"))
}

/// Looks for a sound file in the index at the start of a package.
fn package_has_sound(path: &Path) -> Result<bool> {
    let mut index = BufReader::new(open_file(path)?.0);
    if !read_name(&mut index)?.starts_with(b"PKGV") {
        return Ok(false);
    }
    for _ in 0..read_u32(&mut index)?.min(MAX_PACKAGE_ENTRIES) {
        let name = read_name(&mut index)?;
        if extension_in(
            Path::new(&*String::from_utf8_lossy(&name)),
            SOUND_EXTENSIONS,
        ) {
            return Ok(true);
        }
        // Where the file is and how long.
        read_u32(&mut index)?;
        read_u32(&mut index)?;
    }
    Ok(false)
}

fn read_u32(from: &mut impl Read) -> Result<u32> {
    let mut bytes = [0; 4];
    from.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_name(from: &mut impl Read) -> Result<Vec<u8>> {
    let length = read_u32(from)?;
    if length > MAX_PACKAGE_NAME {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut name = vec![0; length as usize];
    from.read_exact(&mut name)?;
    Ok(name)
}

/// Whether `dir` holds a sound file, in it or further down. Links are not followed.
fn holds_sound_file(dir: &Path) -> bool {
    let mut folders = vec![dir.to_path_buf()];
    let mut seen = 0;
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            seen += 1;
            if seen > MAX_FILES {
                return false;
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(entry.path()),
                Ok(kind) if kind.is_file() && extension_in(&entry.path(), SOUND_EXTENSIONS) => {
                    return true;
                }
                _ => {}
            }
        }
    }
    false
}

fn extension_in(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extensions.iter().any(|e| e.eq_ignore_ascii_case(extension)))
}

/// Tells the containers apart by how they begin, as the player does; the name may be wrong.
fn video_has_sound(path: &Path) -> bool {
    /// The stream type "audio" of a WMV.
    const WMV_AUDIO: &[u8] = b"\x40\x9e\x69\xf8\x4d\x5b\xcf\x11\xa8\xfd\x00\x80\x5f\x5c\x44\x2b";
    let Ok((mut file, _)) = open_file(path) else {
        return false;
    };
    let mut header = Vec::new();
    if file
        .by_ref()
        .take(HEADER_BYTES)
        .read_to_end(&mut header)
        .is_err()
    {
        return false;
    }
    match header.as_slice() {
        [0x1a, 0x45, 0xdf, 0xa3, ..] => matroska_has_sound(&header),
        [b'R', b'I', b'F', b'F', ..] => contains(&header, b"auds"),
        [0x30, 0x26, 0xb2, 0x75, ..] => contains(&header, WMV_AUDIO),
        _ => mp4_has_sound(&mut file).unwrap_or(false),
    }
}

fn contains(data: &[u8], wanted: &[u8]) -> bool {
    data.windows(wanted.len()).any(|part| part == wanted)
}

/// WebM and MKV: looks for a track whose codec is called `A_...`, before the first pictures.
fn matroska_has_sound(header: &[u8]) -> bool {
    let first_cluster = header
        .windows(4)
        .position(|id| id == [0x1f, 0x43, 0xb6, 0x75]);
    header[..first_cluster.unwrap_or(header.len())]
        .windows(4)
        .any(|part| matches!(part, [0x86, 0x80..=0xff, b'A', b'_']))
}

/// MP4 and MOV: whether one of the sound tracks has something on it.
fn mp4_has_sound(file: &mut (impl Read + Seek)) -> Option<bool> {
    let moov = read_moov(file)?;
    let mut tracks = boxes(&moov).filter(|(name, _)| name == b"trak");
    Some(tracks.any(|(_, track)| {
        find_box(track, &[b"mdia", b"hdlr"]).and_then(|hdlr| hdlr.get(8..12)) == Some(b"soun")
            // What cannot be told, as in a file made of fragments, counts as sound.
            && !find_box(track, &[b"mdia", b"minf", b"stbl"])
                .and_then(|table| is_blank(file, table))
                .unwrap_or(false)
    }))
}

/// The content of the `moov` box, which may come after all of the video.
fn read_moov(file: &mut (impl Read + Seek)) -> Option<Vec<u8>> {
    let mut at = 0;
    for _ in 0..MAX_BOXES {
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut head = Vec::with_capacity(16);
        file.by_ref().take(16).read_to_end(&mut head).ok()?;
        let (start, size) = match be_u32(&head, 0)? {
            0 => (8, u64::MAX),
            1 => (16, be_u64(&head, 8)?),
            size => (8, u64::from(size)),
        };
        let length = size.checked_sub(start)?;
        if head.get(4..8)? == b"moov" {
            file.seek(SeekFrom::Start(at + start)).ok()?;
            let mut moov = Vec::new();
            file.take(length.min(MAX_MOOV_BYTES))
                .read_to_end(&mut moov)
                .ok()?;
            return Some(moov);
        }
        at = at.checked_add(size)?;
    }
    None
}

/// Whether nothing is on the sound track with this `stbl` table. Many videos carry such a track:
/// the encoder was given silence and wrote the same frame over and over, so the track looks the
/// same wherever it is read. Real sound does not, however faint.
fn is_blank(file: &mut (impl Read + Seek), table: &[u8]) -> Option<bool> {
    let sizes = find_box(table, &[b"stsz"])?;
    let count = be_u32(sizes, 8)?;
    let frame = match be_u32(sizes, 4)? {
        0 => {
            let (sizes, _) = sizes.get(12..)?.as_chunks::<4>();
            let total: u64 = sizes.iter().map(|size| be_number(size)).sum();
            u32::try_from(total / u64::from(count.max(1))).ok()?
        }
        same => same,
    };
    let (offsets, width) = match find_box(table, &[b"stco"]) {
        Some(offsets) => (offsets, 4),
        None => (find_box(table, &[b"co64"])?, 8),
    };
    // The first piece is left out: encoders begin with a frame of their own.
    let pieces: Vec<u64> = offsets
        .get(8..)?
        .chunks_exact(width)
        .skip(1)
        .map(be_number)
        .collect();
    if pieces.len() < 2 || frame == 0 {
        return None;
    }
    let mut first = None;
    for &piece in pieces.iter().step_by(pieces.len().div_ceil(PROBES)) {
        let mut start = vec![0; frame.min(PROBE_BYTES) as usize];
        file.seek(SeekFrom::Start(piece)).ok()?;
        file.read_exact(&mut start).ok()?;
        if *first.get_or_insert_with(|| start.clone()) != start {
            return Some(false);
        }
    }
    Some(true)
}

/// The boxes in a piece of an MP4, each with its name and content, up to the first broken one.
fn boxes(data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut rest = data;
    std::iter::from_fn(move || {
        let (start, end) = match be_u32(rest, 0)? {
            0 => (8, rest.len()),
            1 => (16, usize::try_from(be_u64(rest, 8)?).ok()?),
            size => (8, size as usize),
        };
        let (name, content) = (rest.get(4..8)?, rest.get(start..end)?);
        rest = &rest[end..];
        Some((name, content))
    })
}

/// The content of the box that is reached through the boxes named in `path`.
fn find_box<'a>(data: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    path.iter().try_fold(data, |data, wanted| {
        let mut found = boxes(data).filter(|(name, _)| name == wanted);
        found.next().map(|(_, content)| content)
    })
}

fn be_number(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(0, |sum, byte| (sum << 8) | u64::from(*byte))
}

fn be_u32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn be_u64(data: &[u8], at: usize) -> Option<u64> {
    data.get(at..at + 8).map(be_number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::path::PathBuf;

    fn mp4_box(name: &[u8; 4], content: &[u8]) -> Vec<u8> {
        [
            &(content.len() as u32 + 8).to_be_bytes(),
            &name[..],
            content,
        ]
        .concat()
    }

    /// An MP4 with one track of the kind `kind`, which lies in the file as these pieces.
    fn mp4(kind: &[u8; 4], pieces: &[&str], wide: bool) -> Vec<u8> {
        let mut file = mp4_box(b"ftyp", b"isom");
        let size = pieces.concat().len() as u64;
        if wide {
            file.extend([&[0, 0, 0, 1], &b"mdat"[..], &(size + 16).to_be_bytes()].concat());
        } else {
            file.extend([&(size as u32 + 8).to_be_bytes(), &b"mdat"[..]].concat());
        }
        let count = (pieces.len() as u32).to_be_bytes();
        let mut sizes = [&[0; 8], &count[..]].concat();
        let mut offsets = [&[0; 4], &count[..]].concat();
        for piece in pieces {
            sizes.extend((piece.len() as u32).to_be_bytes());
            let at = file.len() as u64;
            offsets.extend(if wide {
                at.to_be_bytes().to_vec()
            } else {
                (at as u32).to_be_bytes().to_vec()
            });
            file.extend(piece.as_bytes());
        }
        let offsets = mp4_box(if wide { b"co64" } else { b"stco" }, &offsets);
        let table = mp4_box(b"stbl", &[mp4_box(b"stsz", &sizes), offsets].concat());
        let handler = mp4_box(b"hdlr", &[&[0; 8], &kind[..], &[0; 12]].concat());
        let media = mp4_box(b"mdia", &[handler, mp4_box(b"minf", &table)].concat());
        file.extend(mp4_box(b"moov", &mp4_box(b"trak", &media)));
        file
    }

    fn mp4_sounds(file: &[u8]) -> bool {
        mp4_has_sound(&mut Cursor::new(file)).unwrap_or(false)
    }

    #[test]
    fn a_video_needs_a_sound_track_with_something_on_it() {
        for wide in [false, true] {
            assert!(!mp4_sounds(&mp4(b"vide", &["abc", "def", "ghi"], wide)));
            assert!(mp4_sounds(&mp4(b"soun", &["abc", "def", "ghi"], wide)));
            assert!(!mp4_sounds(&mp4(
                b"soun",
                &["abc", "---", "---", "---"],
                wide
            )));
            // Too little to compare, and a file whose sound lies in fragments.
            assert!(mp4_sounds(&mp4(b"soun", &["---", "---"], wide)));
            assert!(mp4_sounds(&mp4(b"soun", &[], wide)));
        }
        let mut late = vec!["---"; 1000];
        late[900..950].fill("abc");
        assert!(mp4_sounds(&mp4(b"soun", &late, false)));
    }

    #[test]
    fn a_broken_video_is_no_problem() {
        let whole = mp4(b"soun", &["abc", "def", "ghi"], true);
        for end in 0..whole.len() {
            mp4_sounds(&whole[..end]);
            let mut broken = whole.clone();
            broken[end] = 0xff;
            mp4_sounds(&broken);
            broken[end] = 0;
            mp4_sounds(&broken);
        }
    }

    #[test]
    fn webm_mkv_avi_and_wmv_name_their_streams_at_the_start() {
        let dir = std::env::temp_dir().join(format!("frame-scene-video-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.MP4");
        let sounds = |parts: &[&[u8]]| {
            fs::write(&path, parts.concat()).unwrap();
            has_sound(&path)
        };
        let webm = b"\x1a\x45\xdf\xa3 webm \xae\x86\x85V_VP9";
        assert!(!sounds(&[webm]));
        assert!(sounds(&[webm, b"\xae\x86\x86A_OPUS"]));
        assert!(!sounds(&[webm, b"\x1f\x43\xb6\x75 \x86\x86A_OPUS"]));
        assert!(!sounds(&[b"RIFF____AVI LIST strh____vids"]));
        assert!(sounds(&[b"RIFF____AVI LIST strh____vids strh____auds"]));
        let wmv = b"\x30\x26\xb2\x75\x8e\x66\xcf\x11";
        assert!(!sounds(&[wmv]));
        assert!(sounds(&[
            wmv,
            b"\x40\x9e\x69\xf8\x4d\x5b\xcf\x11\xa8\xfd\x00\x80\x5f\x5c\x44\x2b"
        ]));
        assert!(!sounds(&[]));
        let picture = dir.join("a.png");
        fs::write(&picture, mp4(b"soun", &["abc", "def", "ghi"], false)).unwrap();
        assert!(!has_sound(&picture));
        let _ = fs::remove_dir_all(dir);
    }

    fn package(files: &[&str]) -> Vec<u8> {
        let name = |name: &str| [&(name.len() as u32).to_le_bytes(), name.as_bytes()].concat();
        let mut index = [
            name("PKGV0001"),
            (files.len() as u32).to_le_bytes().to_vec(),
        ]
        .concat();
        for file in files {
            index.extend([name(file), vec![0; 8]].concat());
        }
        index
    }

    /// A folder of wallpapers, which goes away with it.
    struct Library(PathBuf);

    impl Library {
        fn new(name: &str) -> Self {
            let name = format!("frame-scene-{name}-{}", std::process::id());
            Self(std::env::temp_dir().join(name))
        }

        fn add(&self, path: &str, content: impl AsRef<[u8]>) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }

        fn sounds(&self, wallpaper: &str) -> bool {
            has_sound(&self.0.join(wallpaper))
        }
    }

    impl Drop for Library {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_scene_lists_its_sounds_in_its_package() {
        let library = Library::new("scenes");
        let scene = r#"{"type":"scene","file":"scene.json"}"#;
        for (name, content) in [
            ("loud", package(&["scene.json", "sounds/Rain.MP3"])),
            ("quiet", package(&["scene.json", "materials/mp3.tex"])),
            (
                "cut",
                package(&["scene.json", "sounds/rain.mp3"])[..40].to_vec(),
            ),
            ("other", b"PK\x03\x04 sounds/rain.mp3".to_vec()),
        ] {
            library.add(&format!("{name}/project.json"), scene);
            library.add(&format!("{name}/scene.pkg"), content);
        }
        let long = package(&[&"x".repeat(5000), "sounds/rain.mp3"]);
        library.add("long/project.json", scene);
        library.add("long/scene.pkg", long);
        assert!(!library.sounds("long"));
        assert!(library.sounds("loud"));
        assert!(!library.sounds("quiet"));
        assert!(!library.sounds("cut"));
        assert!(!library.sounds("other"));

        // One that is being made has no package yet.
        library.add("loose/project.json", scene);
        library.add("loose/music.mp3", "");
        assert!(!library.sounds("loose"));
        library.add("loose/sounds/rain/1.ogg", "");
        assert!(library.sounds("loose"));
    }

    #[test]
    fn other_kinds_of_wallpapers() {
        let library = Library::new("kinds");
        let loud = mp4(b"soun", &["abc", "def", "ghi"], false);
        library.add("video/project.json", r#"{"type":"Video","file":"a.mp4"}"#);
        library.add("video/a.mp4", &loud);
        assert!(library.sounds("video"));
        library.add(
            "outside/project.json",
            r#"{"type":"video","file":"../video/a.mp4"}"#,
        );
        assert!(!library.sounds("outside"));

        library.add("web/project.json", r#"{"type":"web","file":"index.html"}"#);
        library.add("web/js/app.js", "");
        assert!(!library.sounds("web"));
        library.add("web/media/loop.opus", "");
        assert!(library.sounds("web"));

        // A preset has the sound of the wallpaper it plays, and only of one beside it.
        library.add(
            "1/project.json",
            r#"{"type":"preset","dependency":"video"}"#,
        );
        library.add("2/project.json", r#"{"type":"preset","dependency":"1"}"#);
        library.add(
            "3/project.json",
            r#"{"type":"preset","dependency":"../3/video"}"#,
        );
        library.add("4/project.json", r#"{"type":"preset","dependency":"gone"}"#);
        assert!(library.sounds("1"));
        assert!(!library.sounds("2") && !library.sounds("3") && !library.sounds("4"));

        library.add("stream/project.json", r#"{"type":"video"}"#);
        let mut stream = StreamManifest {
            schema_version: crate::STREAM_MANIFEST_SCHEMA_VERSION,
            provider: "youtube".into(),
            video_id: "dQw4w9WgXcQ".into(),
            source_url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ".into(),
            quality: "1080p".into(),
            include_audio: false,
            is_live: false,
            title: String::new(),
            channel: String::new(),
        };
        stream.save_to_dir(&library.0.join("stream")).unwrap();
        assert!(!library.sounds("stream"));
        stream.include_audio = true;
        stream.save_to_dir(&library.0.join("stream")).unwrap();
        assert!(library.sounds("stream"));
        assert!(!library.sounds("nowhere"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pipes_do_not_block_and_links_are_not_followed() {
        let library = Library::new("special");
        library.add("video/project.json", r#"{"type":"video","file":"a.mp4"}"#);
        let made = std::process::Command::new("mkfifo")
            .arg(library.0.join("video/a.mp4"))
            .status();
        assert!(made.is_ok_and(|status| status.success()));
        assert!(!library.sounds("video"));

        library.add("music/song.mp3", "");
        library.add("web/project.json", r#"{"type":"web","file":"index.html"}"#);
        std::os::unix::fs::symlink(library.0.join("music"), library.0.join("web/music")).unwrap();
        std::os::unix::fs::symlink(&library.0, library.0.join("web/loop")).unwrap();
        assert!(!library.sounds("web"));
    }
}
