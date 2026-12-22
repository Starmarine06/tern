//! What the preview shows beyond a thumbnail: coloured code, tidy JSON, a hex
//! dump of binary files, what is inside a folder or zip, and picture sizes.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::SystemTime;

use eframe::egui::{self, Color32, FontId, Ui, text::LayoutJob};
use tern_core::human_size;
use tern_ui::Palette;

use crate::view::kind_icon;

/// The most entries of a folder or zip that are listed.
pub(crate) const LISTED: usize = 500;

/// A kind of text, which decides its colour.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Tok {
    Plain,
    Comment,
    Str,
    Num,
    Key,
    Tag,
    /// The offsets down the side of a hex dump.
    Dim,
}

pub(crate) type Line = Vec<(String, Tok)>;

/// A name, whether it is a folder, and its size.
pub(crate) type Item = (String, bool, u64);

struct Lang {
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    quotes: &'static str,
    code: bool,
    markup: bool,
    markdown: bool,
}

fn lang(extension: &str) -> Lang {
    const C: &[&str] = &["//"];
    const HASH: &[&str] = &["#"];
    let mut l = Lang {
        line: &[],
        block: None,
        quotes: "\"'",
        code: true,
        markup: false,
        markdown: false,
    };
    match extension {
        "rs" | "go" | "swift" | "kt" | "scala" => {
            l.line = C;
            l.block = Some(("/*", "*/"));
            l.quotes = "\"";
        }
        "js" | "mjs" | "ts" | "tsx" | "jsx" | "c" | "cpp" | "cc" | "h" | "hpp" | "cs" | "java"
        | "php" | "dart" | "gd" | "glsl" | "hlsl" => {
            l.line = C;
            l.block = Some(("/*", "*/"));
            l.quotes = "\"'`";
        }
        "css" | "scss" | "less" => {
            l.line = C;
            l.block = Some(("/*", "*/"));
        }
        "py" | "sh" | "bash" | "ps1" | "rb" | "pl" | "r" | "yml" | "yaml" | "toml" | "conf"
        | "gitignore" | "env" => l.line = HASH,
        "ini" | "cfg" | "inf" => {
            l.line = &[";", "#"];
            l.code = false;
        }
        "sql" | "lua" | "hs" => {
            l.line = &["--"];
            l.block = Some(("/*", "*/"));
        }
        "bat" | "cmd" => l.line = &["rem ", "REM ", "::"],
        "html" | "htm" | "xml" | "svg" | "xaml" | "csproj" | "plist" | "xhtml" => {
            l.block = Some(("<!--", "-->"));
            l.markup = true;
            l.code = false;
        }
        "md" | "markdown" => {
            l.markdown = true;
            l.code = false;
        }
        "json" | "jsonc" | "json5" | "lock" => {
            l.line = C;
            l.quotes = "\"";
        }
        _ => {
            l.code = false;
            l.quotes = "";
        }
    }
    l
}

const KEYWORDS: &[&str] = &[
    "fn",
    "let",
    "mut",
    "pub",
    "struct",
    "enum",
    "impl",
    "trait",
    "use",
    "mod",
    "match",
    "if",
    "else",
    "for",
    "while",
    "loop",
    "return",
    "const",
    "static",
    "def",
    "class",
    "import",
    "from",
    "as",
    "in",
    "is",
    "not",
    "and",
    "or",
    "None",
    "True",
    "False",
    "self",
    "function",
    "var",
    "new",
    "null",
    "true",
    "false",
    "async",
    "await",
    "try",
    "catch",
    "except",
    "finally",
    "throw",
    "int",
    "void",
    "string",
    "bool",
    "char",
    "float",
    "double",
    "public",
    "private",
    "protected",
    "namespace",
    "using",
    "package",
    "interface",
    "extends",
    "implements",
    "switch",
    "case",
    "break",
    "continue",
    "default",
    "type",
    "typeof",
    "where",
    "yield",
    "with",
    "pass",
    "lambda",
    "this",
    "super",
    "static",
    "final",
    "echo",
    "fi",
    "then",
    "do",
    "done",
    "elif",
    "select",
    "insert",
    "update",
    "delete",
    "create",
    "table",
    "values",
    "set",
    "unsafe",
    "dyn",
    "ref",
    "move",
    "crate",
    "extern",
    "export",
    "module",
    "end",
    "nil",
    "undefined",
];

fn push(line: &mut Line, token: Tok, text: &str) {
    if text.is_empty() {
        return;
    }
    match line.last_mut() {
        Some((last, was)) if *was == token => last.push_str(text),
        _ => line.push((text.to_owned(), token)),
    }
}

/// Splits `text` into lines of coloured pieces. The language comes from the
/// file extension; anything unknown stays plain.
pub(crate) fn tokenise(text: &str, extension: &str) -> Vec<Line> {
    let l = lang(extension);
    let mut block_end: Option<&str> = None;
    let mut lines = Vec::new();
    for raw in text.lines() {
        let chars: Vec<char> = raw.chars().collect();
        let mut line: Line = Vec::new();
        let mut i = 0;
        if l.markdown {
            let trimmed = raw.trim_start();
            if trimmed.starts_with('#') {
                push(&mut line, Tok::Key, raw);
            } else if trimmed.starts_with('>') {
                push(&mut line, Tok::Comment, raw);
            } else {
                // `code` spans.
                let mut inside = false;
                for part in raw.split_inclusive('`') {
                    let ticks = part.ends_with('`');
                    push(&mut line, if inside { Tok::Str } else { Tok::Plain }, part);
                    if ticks {
                        inside = !inside;
                    }
                }
            }
            lines.push(line);
            continue;
        }
        let rest_of = |from: usize| chars[from..].iter().collect::<String>();
        let starts = |at: usize, marker: &str| {
            marker
                .chars()
                .enumerate()
                .all(|(k, c)| chars.get(at + k) == Some(&c))
        };
        while i < chars.len() {
            if let Some(end) = block_end {
                let mut j = i;
                while j < chars.len() && !starts(j, end) {
                    j += 1;
                }
                let stop = if j < chars.len() {
                    block_end = None;
                    j + end.chars().count()
                } else {
                    chars.len()
                };
                push(
                    &mut line,
                    Tok::Comment,
                    &chars[i..stop].iter().collect::<String>(),
                );
                i = stop;
                continue;
            }
            let c = chars[i];
            if let Some((open, close)) = l.block
                && starts(i, open)
            {
                block_end = Some(close);
                push(&mut line, Tok::Comment, open);
                i += open.chars().count();
                continue;
            }
            if l.line.iter().any(|m| starts(i, m)) {
                push(&mut line, Tok::Comment, &rest_of(i));
                break;
            }
            if l.markup && c == '<' {
                let mut j = i;
                while j < chars.len() && chars[j] != '>' {
                    j += 1;
                }
                let stop = (j + 1).min(chars.len());
                push(
                    &mut line,
                    Tok::Tag,
                    &chars[i..stop].iter().collect::<String>(),
                );
                i = stop;
                continue;
            }
            if l.quotes.contains(c) {
                let mut j = i + 1;
                while j < chars.len() && chars[j] != c {
                    j += if chars[j] == '\\' { 2 } else { 1 };
                }
                let stop = (j + 1).min(chars.len());
                push(
                    &mut line,
                    Tok::Str,
                    &chars[i..stop].iter().collect::<String>(),
                );
                i = stop;
                continue;
            }
            let word = |ch: char| ch.is_alphanumeric() || ch == '_';
            let after_word = i > 0 && word(chars[i - 1]);
            if c.is_ascii_digit() && !after_word && !l.markup && (l.code || !l.quotes.is_empty()) {
                let mut j = i;
                while j < chars.len()
                    && (chars[j].is_alphanumeric() || chars[j] == '.' || chars[j] == '_')
                {
                    j += 1;
                }
                push(&mut line, Tok::Num, &chars[i..j].iter().collect::<String>());
                i = j;
                continue;
            }
            if (c.is_alphabetic() || c == '_') && !after_word {
                let mut j = i;
                while j < chars.len() && word(chars[j]) {
                    j += 1;
                }
                let name: String = chars[i..j].iter().collect();
                let key = l.code && KEYWORDS.contains(&name.as_str());
                push(&mut line, if key { Tok::Key } else { Tok::Plain }, &name);
                i = j;
                continue;
            }
            push(&mut line, Tok::Plain, &c.to_string());
            i += 1;
        }
        lines.push(line);
    }
    lines
}

/// A one-line JSON file, laid out so it can be read.
pub(crate) fn tidy_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    let (mut depth, mut in_string, mut escaped) = (0usize, false, false);
    let mut chars = text.trim().chars().peekable();
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        out.push_str(&"  ".repeat(depth));
    };
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '{' | '[' => {
                out.push(c);
                let close = if c == '{' { '}' } else { ']' };
                while chars.peek().is_some_and(|n| n.is_whitespace()) {
                    chars.next();
                }
                if chars.peek() == Some(&close) {
                    out.push(close);
                    chars.next();
                } else {
                    depth += 1;
                    newline(&mut out, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(c);
                newline(&mut out, depth);
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    out
}

/// Sixteen bytes to a row: offset, hex, then the printable characters.
pub(crate) fn hex_dump(bytes: &[u8]) -> Vec<Line> {
    bytes
        .chunks(16)
        .enumerate()
        .map(|(row, chunk)| {
            let hex: String = (0..16)
                .map(|k| {
                    chunk
                        .get(k)
                        .map_or("   ".to_owned(), |b| format!("{b:02x} "))
                })
                .collect();
            let shown: String = chunk
                .iter()
                .map(|&b| {
                    if (0x20..0x7f).contains(&b) {
                        b as char
                    } else {
                        '.'
                    }
                })
                .collect();
            vec![
                (format!("{:06x}  ", row * 16), Tok::Dim),
                (hex, Tok::Plain),
                (format!(" {shown}"), Tok::Str),
            ]
        })
        .collect()
}

/// The pixel size of a PNG, GIF, BMP, WebP or JPEG, read from its header.
pub(crate) fn picture_size(path: &Path) -> Option<(u32, u32)> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(256 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    size_in(&bytes)
}

fn size_in(b: &[u8]) -> Option<(u32, u32)> {
    let be32 = |at: usize| {
        b.get(at..at + 4)
            .map(|s| u32::from_be_bytes(s.try_into().unwrap()))
    };
    let le16 = |at: usize| {
        b.get(at..at + 2)
            .map(|s| u32::from(u16::from_le_bytes(s.try_into().unwrap())))
    };
    let le32 = |at: usize| {
        b.get(at..at + 4)
            .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
    };
    if b.starts_with(b"\x89PNG") {
        return Some((be32(16)?, be32(20)?));
    }
    if b.starts_with(b"GIF8") {
        return Some((le16(6)?, le16(8)?));
    }
    if b.starts_with(b"BM") {
        // A bottom-up bitmap stores its height as a negative number.
        return Some((le32(18)?, (le32(22)? as i32).unsigned_abs()));
    }
    if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        return match b.get(12..16)? {
            b"VP8X" => {
                let m = |at: usize| {
                    b.get(at..at + 3)
                        .map(|s| u32::from(s[0]) | u32::from(s[1]) << 8 | u32::from(s[2]) << 16)
                };
                Some((m(24)? + 1, m(27)? + 1))
            }
            b"VP8 " => Some((le16(26)? & 0x3fff, le16(28)? & 0x3fff)),
            b"VP8L" => {
                let v = le32(21)?;
                Some(((v & 0x3fff) + 1, ((v >> 14) & 0x3fff) + 1))
            }
            _ => None,
        };
    }
    if b.starts_with(&[0xFF, 0xD8]) {
        let mut at = 2;
        while at + 9 < b.len() {
            if b[at] != 0xFF {
                at += 1;
                continue;
            }
            let marker = b[at + 1];
            if marker == 0xFF {
                at += 1;
                continue;
            }
            if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                let h = u32::from(u16::from_be_bytes([b[at + 5], b[at + 6]]));
                let w = u32::from(u16::from_be_bytes([b[at + 7], b[at + 8]]));
                return Some((w, h));
            }
            let len = usize::from(u16::from_be_bytes([b[at + 2], b[at + 3]]));
            at += 2 + len;
        }
    }
    None
}

/// What a folder, zip or picture holds, read off the main thread.
pub(crate) enum Info {
    Folder(Vec<Item>),
    Archive(Vec<Item>),
    Pixels(u32, u32),
    Nothing,
}

/// A folder's contents: folders first, then by name.
pub(crate) fn contents(folder: &Path) -> Vec<Item> {
    let Ok(read) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut found: Vec<_> = read
        .flatten()
        .take(LISTED)
        .map(|entry| {
            let info = entry.metadata().ok();
            let folder = info.as_ref().is_some_and(std::fs::Metadata::is_dir);
            let size = info.map_or(0, |i| i.len());
            (
                entry.file_name().to_string_lossy().into_owned(),
                folder,
                size,
            )
        })
        .collect();
    found.sort_by_key(|(name, folder, _)| (!folder, name.to_lowercase()));
    found
}

fn inside_zip(path: &Path) -> Vec<Item> {
    let mut found: Vec<Item> = tern_core::archive::list(path, "")
        .map(|entries| {
            entries
                .into_iter()
                .take(LISTED)
                .map(|e| (e.name, e.is_dir, e.size))
                .collect()
        })
        .unwrap_or_default();
    found.sort_by_key(|(name, folder, _)| (!folder, name.to_lowercase()));
    found
}

fn survey(path: &Path, is_dir: bool) -> Info {
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if is_dir {
        Info::Folder(contents(path))
    } else if extension == "zip" {
        Info::Archive(inside_zip(path))
    } else if matches!(
        extension.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp"
    ) {
        picture_size(path).map_or(Info::Nothing, |(w, h)| Info::Pixels(w, h))
    } else {
        Info::Nothing
    }
}

#[derive(Default)]
pub struct Look {
    of: Option<(PathBuf, Option<SystemTime>)>,
    loading: Option<Receiver<Info>>,
    info: Option<Info>,
}

impl Look {
    pub(crate) fn get(
        &mut self,
        path: &Path,
        is_dir: bool,
        modified: Option<SystemTime>,
        ctx: &egui::Context,
    ) -> Option<&Info> {
        let wanted = Some((path.to_path_buf(), modified));
        if self.of != wanted {
            let (tx, rx) = channel();
            let (path, ctx) = (path.to_path_buf(), ctx.clone());
            std::thread::spawn(move || {
                // Fails only if the selection has already moved on.
                let _ = tx.send(survey(&path, is_dir));
                ctx.request_repaint();
            });
            self.of = wanted;
            self.info = None;
            self.loading = Some(rx);
        }
        if let Some(Ok(info)) = self.loading.as_ref().map(Receiver::try_recv) {
            self.info = Some(info);
            self.loading = None;
        }
        self.info.as_ref()
    }
}

fn colour(token: Tok, p: Palette) -> Color32 {
    match token {
        Tok::Plain => p.text,
        Tok::Comment | Tok::Dim => p.muted,
        Tok::Str => p.good,
        Tok::Num => p.folder,
        Tok::Key | Tok::Tag => p.accent,
    }
}

/// Lines of coloured text. Only the rows in view are laid out.
pub(crate) fn paint_lines(
    ui: &mut Ui,
    lines: &[Line],
    numbers: bool,
    size: f32,
    height: Option<f32>,
    p: Palette,
) {
    let font = FontId::monospace(size);
    let row = ui.ctx().fonts_mut(|f| f.row_height(&font));
    let digits = lines.len().max(1).ilog10() as usize + 1;
    let mut area = egui::ScrollArea::both().auto_shrink([false, height.is_none()]);
    if let Some(height) = height {
        area = area.max_height(height);
    }
    area.show_rows(ui, row, lines.len(), |ui, range| {
        for n in range {
            let mut job = LayoutJob::default();
            job.wrap.max_width = f32::INFINITY;
            if numbers {
                job.append(
                    &format!("{:>digits$}  ", n + 1),
                    0.0,
                    egui::TextFormat::simple(font.clone(), p.muted),
                );
            }
            for (piece, token) in &lines[n] {
                job.append(
                    piece,
                    0.0,
                    egui::TextFormat::simple(font.clone(), colour(*token, p)),
                );
            }
            ui.add(egui::Label::new(job).extend());
        }
    });
}

/// Names with an icon and a size, for a folder or a zip.
pub(crate) fn paint_items(ui: &mut Ui, items: &[Item], height: Option<f32>, p: Palette) {
    let count = items.len();
    let note = match count {
        0 => "Empty".to_owned(),
        1 => "1 item".to_owned(),
        LISTED => format!("{count} or more items"),
        _ => format!("{count} items"),
    };
    ui.label(egui::RichText::new(note).small().color(p.muted));
    let row = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
    let mut area = egui::ScrollArea::vertical().auto_shrink([false, height.is_none()]);
    if let Some(height) = height {
        area = area.max_height(height);
    }
    area.show_rows(ui, row, count, |ui, range| {
        for (name, folder, size) in &items[range] {
            let kind = tern_core::kind_of(name, *folder);
            let (symbol, color) = kind_icon(kind, p);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(symbol).color(color));
                ui.add(egui::Label::new(name.as_str()).truncate());
                if !folder {
                    ui.label(
                        egui::RichText::new(human_size(*size))
                            .small()
                            .color(p.muted),
                    );
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(line: &Line) -> Vec<(&str, Tok)> {
        line.iter().map(|(t, k)| (t.as_str(), *k)).collect()
    }

    #[test]
    fn code_is_split_into_comments_strings_numbers_and_keywords() {
        let lines = tokenise("let x = \"hi\"; // note\nfn 42", "rs");
        assert_eq!(
            kinds(&lines[0]),
            [
                ("let", Tok::Key),
                (" x = ", Tok::Plain),
                ("\"hi\"", Tok::Str),
                ("; ", Tok::Plain),
                ("// note", Tok::Comment),
            ]
        );
        assert_eq!(
            kinds(&lines[1]),
            [("fn", Tok::Key), (" ", Tok::Plain), ("42", Tok::Num)]
        );
    }

    #[test]
    fn block_comments_carry_over_lines() {
        let lines = tokenise("a /* one\ntwo */ b", "c");
        assert_eq!(lines[0].last().unwrap().1, Tok::Comment);
        assert_eq!(lines[1][0], ("two */".to_owned(), Tok::Comment));
        assert_eq!(lines[1].last().unwrap().1, Tok::Plain);
    }

    #[test]
    fn unknown_files_stay_plain() {
        let lines = tokenise("if 1 // x", "weird");
        assert!(lines[0].iter().all(|(_, k)| *k == Tok::Plain));
    }

    #[test]
    fn minified_json_is_laid_out() {
        let tidy = tidy_json("{\"a\":[1,2],\"b\":{},\"c\":\"x,y\"}");
        assert_eq!(
            tidy,
            "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": {},\n  \"c\": \"x,y\"\n}"
        );
    }

    #[test]
    fn hex_rows_show_offset_bytes_and_text() {
        let rows = hex_dump(b"Hi\x00");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0].0, "000000  ");
        assert!(rows[0][1].0.starts_with("48 69 00 "));
        assert_eq!(rows[0][2].0, " Hi.");
    }

    #[test]
    fn picture_sizes_come_from_the_header() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend([0, 0, 1, 0, 0, 0, 0, 200]);
        assert_eq!(size_in(&png), Some((256, 200)));
        assert_eq!(size_in(b"GIF89a\x10\x00\x20\x00"), Some((16, 32)));
        let jpeg = [
            0xFF, 0xD8, 0xFF, 0xC0, 0, 0x11, 8, 0x00, 0x60, 0x00, 0x80, 3, 0, 0, 0, 0, 0,
        ];
        assert_eq!(size_in(&jpeg), Some((128, 96)));
        assert_eq!(size_in(b"nothing"), None);
    }
}
