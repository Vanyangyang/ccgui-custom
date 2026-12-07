use super::{db_error, local_file::Directory, Caller};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Cursor, Read, Write},
    path::Path,
};

pub(super) const MAX_WRITE: usize = 256 * 1024;
pub(super) const MAX_REVIEW_WRITE: usize = 64 * 1024;
const MAX_TEXT_RESULT: usize = 16 * 1024;
const MAX_INPUT: usize = 8 * 1024 * 1024;
const READ_BYTES: usize = 1024 * 1024;
const READ_IMAGES: usize = 6;
const READ_CALLS: usize = 64;

fn read_limited(file: File, max: usize) -> Result<Vec<u8>, String> {
    if file.metadata().map_err(|e| e.to_string())?.len() > max as u64 {
        return Err("File exceeds the workspace read limit".into());
    }
    let mut bytes = Vec::new();
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > max {
        return Err("File exceeds the workspace read limit".into());
    }
    Ok(bytes)
}

fn snapshot(
    dir: &Directory,
    name: &OsStr,
) -> Result<(String, Option<std::fs::Permissions>), String> {
    match dir.read(name) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(("absent".into(), None)),
        Err(e) => Err(e.to_string()),
        Ok(file) => {
            let permissions = file.metadata().map_err(|e| e.to_string())?.permissions();
            let bytes = read_limited(file, MAX_WRITE)?;
            if bytes.contains(&0) || std::str::from_utf8(&bytes).is_err() {
                return Err("Only UTF-8 text files may be replaced".into());
            }
            Ok((format!("{:x}", Sha256::digest(bytes)), Some(permissions)))
        }
    }
}

pub(super) fn revision(path: &Path) -> Result<String, String> {
    let parent = path.parent().ok_or("Expected a local file")?;
    let name = path.file_name().ok_or("Expected a local file")?;
    match Directory::open(parent, false) {
        Ok(dir) => snapshot(&dir, name).map(|(revision, _)| revision),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok("absent".into()),
        Err(e) => Err(e.to_string()),
    }
}

// Replace the name, rather than modifying a linked inode in place. This also
// prevents a partial write from changing the original file.
pub(super) fn write_text(path: &Path, text: &str, expected: Option<&str>) -> Result<(), String> {
    let name = path.file_name().ok_or("Expected a local file")?;
    let parent = path.parent().ok_or("Expected a local file")?;
    let dir = Directory::open(parent, true).map_err(|e| e.to_string())?;
    let (before, permissions) = snapshot(&dir, name)?;
    if expected.is_some_and(|expected| before != expected) {
        return Err("The file changed after this write was proposed. Review a new write.".into());
    }
    let temporary = format!(".ccgui-write-{}", uuid::Uuid::new_v4());
    let tmp = OsStr::new(&temporary);
    let mut file = dir.create(tmp).map_err(|e| e.to_string())?;
    let result = (|| {
        file.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)
                .map_err(|e| e.to_string())?;
        }
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        if snapshot(&dir, name)?.0 != before {
            return Err("The file changed during the write".into());
        }
        dir.replace(tmp, name).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        dir.remove(tmp);
    }
    result
}

fn thumbnail(bytes: Vec<u8>, path: &Path) -> Result<Option<Value>, String> {
    let dimensions = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .into_dimensions()
        .map_err(|_| "Invalid raster image")?;
    if u64::from(dimensions.0) * u64::from(dimensions.1) > 16_000_000 {
        return Ok(None);
    }
    let image = image::load_from_memory(&bytes).map_err(|_| "Invalid raster image")?;
    let preview = image.thumbnail(768, 768).to_rgb8();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 75)
        .encode_image(&preview)
        .map_err(|e| e.to_string())?;
    Ok(Some(
        json!({"kind":"image","path":path,"width":dimensions.0,"height":dimensions.1,
        "previewWidth":preview.width(),"previewHeight":preview.height(),"mimeType":"image/jpeg","data":STANDARD.encode(jpeg)}),
    ))
}

fn text_page(bytes: &[u8], path: &Path, offset: usize, limit: usize) -> Result<Value, String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "Only UTF-8 text and passive raster images are readable")?;
    if text.contains('\0') {
        return Err("Binary file is unavailable for text reading".into());
    }
    let mut lines = text.split_inclusive('\n').skip(offset - 1).peekable();
    let mut rendered = String::new();
    let mut count = 0;
    let mut truncated_line = false;
    while count < limit {
        let Some(line) = lines.peek() else { break };
        if rendered.len() + line.len() > MAX_TEXT_RESULT {
            if rendered.is_empty() {
                rendered.push_str(&line[..line.floor_char_boundary(MAX_TEXT_RESULT)]);
                truncated_line = true;
            }
            break;
        }
        rendered.push_str(lines.next().unwrap());
        count += 1;
    }
    Ok(
        json!({"kind":"text","path":path,"offset":offset,"lines":count,"text":rendered,
        "hasMore":lines.peek().is_some(),"lineTruncated":truncated_line}),
    )
}

pub(super) fn read(
    conn: &Connection,
    caller: &Caller,
    path: &Path,
    args: &Value,
) -> Result<Option<Value>, String> {
    let offset = args["offset"]
        .as_u64()
        .unwrap_or(1)
        .clamp(1, usize::MAX as u64) as usize;
    let limit = args["limit"].as_u64().unwrap_or(120).clamp(1, 2000) as usize;
    let available: bool = conn
        .query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM collaboration.collaboration_read_usage
        WHERE run_id=?1 AND (calls>=?2 OR bytes>=?3))",
            params![caller.run_id, READ_CALLS, READ_BYTES],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    if !available {
        return Ok(None);
    }
    let result = if path.is_dir() {
        let directory = Directory::open(path, false).map_err(|e| e.to_string())?;
        let mut entries = directory.names().map_err(|e| e.to_string())?;
        let scan_limited = entries.len() > 2048;
        entries.truncate(2048);
        entries.retain(|name| !name.starts_with('.'));
        entries.sort();
        let page: Vec<_> = entries
            .iter()
            .skip(offset - 1)
            .take(limit.min(128))
            .collect();
        json!({"kind":"directory","path":path,"entries":page,"offset":offset,"scanLimited":scan_limited,
            "hasMore":offset.saturating_sub(1).saturating_add(page.len())<entries.len()})
    } else {
        let dir = Directory::open(path.parent().ok_or("Expected a local file")?, false)
            .map_err(|e| e.to_string())?;
        let file = dir
            .read(path.file_name().ok_or("Expected a local file")?)
            .map_err(|e| e.to_string())?;
        if file.metadata().map_err(|e| e.to_string())?.len() > MAX_INPUT as u64 {
            return Ok(None);
        }
        let bytes = read_limited(file, MAX_INPUT)?;
        if crate::files::raster_mime(&bytes).is_some() {
            let Some(result) = thumbnail(bytes, path)? else {
                return Ok(None);
            };
            result
        } else {
            text_page(&bytes, path, offset, limit)?
        }
    };
    let bytes = serde_json::to_vec(&result)
        .map_err(|e| e.to_string())?
        .len();
    let images = usize::from(result["kind"] == "image");
    if bytes > READ_BYTES {
        return Ok(None);
    }
    conn.execute(
        "DELETE FROM collaboration.collaboration_read_usage WHERE updated_at < unixepoch()-604800",
        [],
    )
    .map_err(db_error)?;
    let accepted = conn.execute("INSERT INTO collaboration.collaboration_read_usage(run_id,bytes,images,calls) VALUES(?1,?2,?3,1)
        ON CONFLICT(run_id) DO UPDATE SET calls=calls+1,bytes=bytes+excluded.bytes,images=images+excluded.images,updated_at=unixepoch()
        WHERE calls<?4 AND bytes+excluded.bytes<=?5 AND images+excluded.images<=?6",
        params![caller.run_id,bytes,images,READ_CALLS,READ_BYTES,READ_IMAGES]).map_err(db_error)?;
    Ok((accepted == 1).then_some(result))
}
