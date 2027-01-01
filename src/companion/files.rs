//! Bounded, authenticated Companion transfers. A download names a published
//! project link, visible image or Companion upload, never a client-supplied path.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{io::{Read, Seek, SeekFrom, Write}, path::{Component, Path}};

const CHUNK: usize = 192 * 1024;
const MAX: usize = 12 * 1024 * 1024;

pub(super) struct Upload {
    owner: String,
    pane: PaneId,
    name: String,
    bytes: Vec<u8>,
    started: Instant,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Request {
    pane: PaneId,
    version: u64,
    turn: Option<String>,
    queue_key: Option<String>,
    text: String,
    operation: String,
    files: Vec<String>,
    name: String,
    offset: usize,
    checksum: String,
    id: String,
    thread: String,
    thumbnail: bool,
    message: u64,
    index: usize,
}

fn allowed(name: &str) -> bool {
    !name.starts_with('.') && name.len() <= 180
        && !name.contains(['/', '\\', ':']) && !name.contains(char::is_control)
        && matches!(name.rsplit_once('.').map(|(_, x)| x.to_ascii_lowercase()).as_deref(),
            Some("png"|"jpg"|"jpeg"|"gif"|"webp"|"pdf"|"csv"|"tsv"|"txt"|"md"|"json"|"zip"|
                "doc"|"docx"|"xlsx"|"xls"|"pptx"|"mp3"|"mp4"|"wav"|"mov"|"html"|"svg"|
                "ipynb"|"rtf"|"odt"|"ods"|"odp"|"ppt"|"xml"|"webm"|"ogg"|"flac"|"tar"|"gz"))
}

// Non-image attachments may point anywhere on the desktop. Only offer files
// staged by Companion itself, with the exact original name, never draft paths.
pub(super) fn uploaded(path: &Path, name: &str) -> bool {
    path.parent().is_some_and(|p| p == crate::paths::data_dir().join("chat-attachments"))
        && allowed(name) && path.file_name().and_then(|n| n.to_str())
            .and_then(|file| file.strip_suffix(name)).is_some_and(|prefix| {
                prefix.len() == 25 && prefix.as_bytes().as_chunks::<5>().0.iter().all(|chunk|
                    chunk[4] == b'-' && chunk[..4].iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
            })
}

pub(super) fn links(text: &str) -> Vec<Value> {
    use pulldown_cmark::{Event, Parser, Tag};
    Parser::new(text).filter_map(|event| {
        let Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) = event else { return None };
        if dest_url.len() > 1024 || crate::platform::web_url(&dest_url) { return None; }
        let name = dest_url.rsplit(['/', '\\']).next()?;
        allowed(name).then(|| json!({"url":dest_url.as_ref(), "name":name.replace("%20"," ")}))
    }).take(12).collect()
}

fn read_chunk(root: &Path, url: &str, offset: usize, checksum: &str, thumbnail: bool) -> Option<Value> {
    use crate::ui::chat_autocomplete::{ResolvedLink, resolve_markdown_link};
    let ResolvedLink::OpenFile { path, .. } = resolve_markdown_link(url, root)? else { return None };
    // Reject traversal, hidden files, symlinks (including intermediate ones) and devices.
    let mut checked = root.to_owned();
    for part in path.strip_prefix(root).ok()?.components() {
        let Component::Normal(name) = part else { return None };
        if name.to_str()?.starts_with('.') || name.to_str()?.contains(':') { return None; }
        checked.push(name);
        if checked.symlink_metadata().ok()?.is_symlink() { return None; }
    }
    let name = checked.file_name()?.to_str()?;
    if !allowed(name) || !checked.canonicalize().ok()?.starts_with(root.canonicalize().ok()?) || !checked.is_file() { return None; }
    transfer(&checked, name, offset, checksum, thumbnail, false)
}

fn transfer(path: &Path, name: &str, offset: usize, checksum: &str, thumbnail: bool, attachment: bool) -> Option<Value> {
    if !path.symlink_metadata().ok()?.is_file() { return None; }
    let mut f = std::fs::File::open(path).ok()?;
    let metadata = f.metadata().ok()?;
    let size = usize::try_from(metadata.len()).ok()?;
    if size > MAX || offset > size { return None; }
    if thumbnail || attachment {
        use image::ImageFormat;
        let format = ImageFormat::from_path(name).ok()?;
        if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif) {
            return None;
        }
        let mut header = [0; 16];
        f.read_exact(&mut header).ok()?;
        if image::guess_format(&header).ok()? != format { return None; }
        // Only a tap requests the original. Keep automatic previews small enough
        // for a single relay response, and bound decoder memory for untrusted files.
        if thumbnail && size > 128*1024 {
            if offset != 0 { return None; }
            f.rewind().ok()?;
            let mut decoder = image::ImageReader::with_format(std::io::BufReader::new(f), format);
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(12000);
            limits.max_image_height = Some(12000);
            limits.max_alloc = Some(96*1024*1024);
            decoder.limits(limits);
            let thumb = decoder.decode().ok()?.thumbnail(480, 480).to_rgb8();
            let mut bytes = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 82).encode_image(&thumb).ok()?;
            return Some(json!({"size":bytes.len(),"name":"preview.jpg","data":STANDARD.encode(bytes)}));
        }
    }
    f.seek(SeekFrom::Start(offset as u64)).ok()?;
    let mut bytes = vec![0; (size-offset).min(CHUNK)];
    f.read_exact(&mut bytes).ok()?;
    let mut reply = json!({"size":size,"name":name,"data":STANDARD.encode(&bytes)});
    // Pin the remaining chunks on the first read. At most 63 digests per file and
    // one chunk of memory. No retained file handles or re-hashing the entire file per request.
    if offset == 0 && size > CHUNK {
        let mut checksums = Vec::new();
        for start in (CHUNK..size).step_by(CHUNK) {
            let part = &mut bytes[..(size - start).min(CHUNK)];
            f.read_exact(part).ok()?;
            checksums.push(STANDARD.encode(Sha256::digest(part)));
        }
        let after = f.metadata().ok()?;
        if after.len() != metadata.len() || after.modified().ok()? != metadata.modified().ok()? {
            return None;
        }
        reply["checksums"] = json!(checksums);
    } else if offset > 0 && (size > CHUNK || !checksum.is_empty())
        && checksum != STANDARD.encode(Sha256::digest(&bytes))
    {
        return None;
    }
    Some(reply)
}

fn upload(state: &ServerState, req: Request, device: &str) -> Option<Value> {
    let chunk = STANDARD.decode(req.text).ok()?;
    if chunk.is_empty() || chunk.len() > 42*1024 { return None; }
    let mut uploads = state.uploads.lock();
    uploads.retain(|_, u| u.started.elapsed() < Duration::from_secs(1800));
    if uploads.values().map(|u| u.bytes.len()).sum::<usize>() + chunk.len() > MAX*3 { return None; }
    let id = if req.id.is_empty() {
        if req.offset != 0 || !allowed(&req.name) || uploads.len() >= 32 { return None; }
        let id = random_token(24);
        uploads.insert(id.clone(), Upload { owner:device.to_owned(), pane:req.pane, name:req.name,
            bytes:vec![], started:Instant::now() });
        id
    } else { req.id };
    let item = uploads.get_mut(&id)?;
    if item.owner != device || item.pane != req.pane || item.bytes.len() != req.offset
        || req.offset+chunk.len() > MAX { return None; }
    item.bytes.extend(chunk);
    Some(json!({"id":id}))
}

// Keep partially written or rejected attachments out of the persistent store.
// Only the UI thread knows whether a delayed send was accepted.
#[derive(Default)]
struct StagedFiles(Vec<tc_chat::ChatAttachment>);

impl Drop for StagedFiles {
    fn drop(&mut self) {
        for file in &self.0 { let _ = std::fs::remove_file(&file.path); }
    }
}

fn save_files(state: &ServerState, req: &Request, device: &str) -> Option<StagedFiles> {
    if req.files.len() > 8 { return None; }
    let dir = crate::paths::data_dir().join("chat-attachments");
    std::fs::create_dir_all(&dir).ok()?;
    let mut total = 0;
    let mut staged = StagedFiles::default();
    for id in &req.files {
        let (name, bytes) = {
            let uploads = state.uploads.lock();
            let item = uploads.get(id)?;
            total += item.bytes.len();
            if item.pane != req.pane || item.owner != device || total > MAX { return None; }
            (item.name.clone(), item.bytes.clone())
        };
        let path = dir.join(format!("{}-{name}", random_token(20)));
        let mut output = std::fs::File::create_new(&path).ok()?;
        let mut file = tc_chat::ChatAttachment::from_path(path);
        file.display_name = name;
        staged.0.push(file);
        output.write_all(&bytes).ok()?;
    }
    Some(staged)
}

async fn route(state: &Arc<ServerState>, path: &str, body: &[u8], device: &str) -> Option<Value> {
    let req: Request = serde_json::from_slice(body).ok()?;
    if path == "/api/upload" { return upload(state, req, device); }
    if matches!(path, "/api/download" | "/api/chat/history") {
        let root = state.history.read().roots.get(&req.pane)?.clone();
        let history = path == "/api/chat/history";
        let query = if history && req.operation == "message" { native::Query::Message(req.message) }
            else if history { native::Query::Before(req.message) }
            else if let Some(key) = req.queue_key { native::Query::QueueImage(req.message.try_into().ok()?, key) }
            else { native::Query::Message(req.message) };
        let (reply, mut rx) = watch::channel(None);
        state.tx.send(AppMsg::Companion(CompanionCmd::ReadChat { pane:req.pane, thread:req.thread, query, reply })).ok()?;
        state.ctx.request_repaint();
        tokio::time::timeout(Duration::from_secs(8), rx.changed()).await.ok()?.ok()?;
        let page = rx.borrow_and_update().clone()?;
        if history { return Some(json!(page)); }
        let msg = page.items.first()?;
        // A phone may bring multiple photos into view at once. Bound concurrent decodes.
        static DECODERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
        let permit = if req.thumbnail { Some(DECODERS.acquire().await.ok()?) } else { None };
        if msg["role"] == "user" {
            let n = req.index.to_string();
            let image = msg["images"][&n].as_str();
            let id = image.or_else(|| msg["uploads"][&n].as_str())?;
            if id != req.id { return None; }
            let path = page.images.get(id)?.clone();
            let name = msg["files"][req.index].as_str()?.to_owned();
            let is_image = image.is_some();
            if !is_image && (req.thumbnail || !uploaded(&path, &name)) { return None; }
            return tokio::task::spawn_blocking(move || {
                let _permit = permit;
                transfer(&path, &name, req.offset, &req.checksum, req.thumbnail, is_image)
            }).await.ok()?;
        }
        let url = msg["outputs"][req.index]["url"].as_str()?.to_owned();
        return tokio::task::spawn_blocking(move || {
            let _permit = permit;
            read_chunk(&root, &url, req.offset, &req.checksum, req.thumbnail)
        }).await.ok()?;
    }
    let queue = path == "/api/chat/queue";
    if !req.files.is_empty() && !matches!((queue, req.operation.as_str()), (true, "save") | (false, "send" | "steer")) {
        return None;
    }
    let (req, mut staged) = if req.files.is_empty() { (req, StagedFiles::default()) } else {
        let server = state.clone();
        let owner = device.to_owned();
        tokio::task::spawn_blocking(move || {
            let files = save_files(&server, &req, &owner)?;
            Some((req, files))
        }).await.ok()??
    };
    let (reply, mut rx) = watch::channel(Value::Null);
    let command = if queue {
        CompanionCmd::Queue { request:serde_json::from_slice(body).ok()?, files:staged.0.clone(), reply }
    } else {
        CompanionCmd::EditDraft {
            pane:req.pane, turn:req.turn, version:req.version, text:req.text, operation:req.operation, files:staged.0.clone(), reply
        }
    };
    state.tx.send(AppMsg::Companion(command)).ok()?;
    staged.0.clear();
    state.ctx.request_repaint();
    tokio::time::timeout(Duration::from_secs(8), rx.changed()).await.ok()?.ok()?;
    let result = rx.borrow().clone();
    if result.get("draft").is_some() || (queue && result["ok"] == true) {
        let mut uploads = state.uploads.lock();
        for id in req.files { uploads.remove(&id); }
    }
    Some(result)
}

pub(super) async fn dispatch(state: &Arc<ServerState>, path: &str, body: &[u8], device: &str) -> DispatchResponse {
    let result = route(state, path, body, device).await;
    DispatchResponse { status:if result.is_some() { 200 } else { 400 }, content_type:"application/json",
        body: result.unwrap_or_else(|| json!({"error":"Unavailable. Check the session, file type and 12 MB limit."})).to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn download_rejects_a_rewritten_chunk_even_when_the_size_is_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("report.txt");
        std::fs::write(&path, vec![b'A'; CHUNK + 8192]).unwrap();
        let first = read_chunk(root, "report.txt", 0, "", false).unwrap();
        let checksum = first["checksums"][0].as_str().unwrap();
        let last = read_chunk(root, "report.txt", CHUNK, checksum, false).unwrap();
        assert_eq!(last["data"], STANDARD.encode([b'A'; 8192]));
        std::fs::write(&path, vec![b'B'; CHUNK + 8192]).unwrap();
        assert!(read_chunk(root, "report.txt", CHUNK, checksum, false).is_none());
        assert!(read_chunk(root, "report.txt", CHUNK, "", false).is_none());
    }

    #[test]
    fn document_handles_only_cover_original_companion_uploads() {
        let name = "notes.txt";
        let dir = crate::paths::data_dir().join("chat-attachments");
        let file = format!("{}-{name}", random_token(20));
        assert!(uploaded(&dir.join(&file), name));
        assert!(!uploaded(&dir.join(&file), "other.txt"));
        assert!(!uploaded(&dir.join(name), name));
        assert!(!uploaded(&dir.join("nested").join(&file), name));
        assert!(!uploaded(&dir.join(format!("{}-.env", random_token(20))), ".env"));
    }

    #[test]
    fn web_and_desktop_agree_on_transfer_formats() {
        let js = include_str!("web_files.js");
        let formats = js.split_once("const extensions=\"").unwrap().1.split_once('"').unwrap().0;
        for ext in formats.split_whitespace() {
            assert!(allowed(&format!("file.{ext}")), "missing extension {ext}");
        }
        for name in [".env", "a.exe", "private.key", "dir/notes.txt", "test.js"] {
            assert!(!allowed(name));
        }
    }

    #[test]
    fn outputs_only_include_local_document_links_and_stay_in_project() {
        let links = links("[file](result.pdf) [site](https://example.org/doc.pdf) [key](.env) `[x](x.txt)`");
        assert_eq!(links.len(), 1);
        let root = std::env::temp_dir().join(random_token(20));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("result.pdf"), b"document").unwrap();
        assert_eq!(read_chunk(&root, "result.pdf", 3, "", false).unwrap()["data"], STANDARD.encode(b"ument"));
        assert!(transfer(&root.join("result.pdf"), "fake.png", 0, "", false, true).is_none());
        assert!(transfer(&root.join("result.pdf"), "result.pdf", 0, "", false, true).is_none());
        assert!(read_chunk(&root, "../result.pdf", 0, "", false).is_none());
        assert!(read_chunk(&root, "result.pdf", 50, "", false).is_none());
        #[cfg(unix)] {
            std::os::unix::fs::symlink(root.join("result.pdf"), root.join("link.pdf")).unwrap();
            assert!(read_chunk(&root, "link.pdf", 0, "", false).is_none());
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
