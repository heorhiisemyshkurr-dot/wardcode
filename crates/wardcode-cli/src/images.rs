//! Pictures from the owner (D-064): from the clipboard (Alt+V) or a file dragged into
//! the window. A terminal cannot paste a picture as text, so WardCode reads the
//! clipboard itself and saves the picture as a PNG file.

use std::path::{Path, PathBuf};

/// Picture files the agents can be shown.
pub const IMAGE_EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

/// The picture file a paste names, if it is one: a dragged file arrives as its path,
/// sometimes in quotes ("C:\a b\shot.png", 'x.png') or after PowerShell's "& ".
pub fn image_path_in(text: &str) -> Option<String> {
    let t = text.trim();
    let t = t.strip_prefix("& ").unwrap_or(t).trim();
    let t = t.trim_matches(|c| c == '"' || c == '\'');
    if t.is_empty() || t.contains('\n') {
        return None;
    }
    let ext = Path::new(t).extension()?.to_str()?.to_lowercase();
    if !IMAGE_EXTENSIONS.contains(&ext.as_str()) || !Path::new(t).is_file() {
        return None;
    }
    Some(std::fs::canonicalize(t).map(|p| plain_path(&p)).unwrap_or_else(|_| t.to_string()))
}

/// A path without Windows' "\\?\" prefix, as people write it.
fn plain_path(p: &Path) -> String {
    let s = p.display().to_string();
    s.strip_prefix(r"\\?\").map(String::from).unwrap_or(s)
}

/// The key that pastes the clipboard's picture: Ctrl+V or Alt+V, in any keyboard layout
/// (with a Cyrillic layout the V key types "м", and only the English one worked, live).
pub fn is_picture_key(k: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
    k.kind == KeyEventKind::Press
        && k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        && matches!(k.code, KeyCode::Char(c) if "vVмМ".contains(c))
}

/// Where pictures from the clipboard are kept: `<data dir>/wardcode/images`.
pub fn images_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("wardcode").join("images"))
}

/// Save the picture in the clipboard as a new PNG file in `dir`; its path. Read in
/// WardCode itself (milliseconds): PowerShell, used before, took seconds to start.
pub fn save_clipboard_image(dir: &Path) -> Result<String, String> {
    let picture = arboard::Clipboard::new()
        .and_then(|mut c| c.get_image())
        .map_err(|e| match e {
            arboard::Error::ContentNotAvailable => "there is no picture in the clipboard".to_string(),
            other => other.to_string(),
        })?;
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let path = dir.join(format!("clipboard-{millis}.png"));
    write_png(&path, picture.width as u32, picture.height as u32, &picture.bytes)
        .map_err(|e| format!("cannot save {}: {e}", path.display()))?;
    Ok(path.display().to_string())
}

/// RGBA pixels as a PNG file.
pub fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    // Screenshots are big: fast compression keeps the paste instant.
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(rgba).map_err(|e| e.to_string())
}
