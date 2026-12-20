//! Bounded, authenticated Companion transfers. A download names a published
//! assistant link, never a path supplied by the HTTP client.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{io::{Read, Seek, SeekFrom, Write}, path::{Component, Path}};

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
    text: String,
    operation: String,
    files: Vec<String>,
    name: String,
    offset: usize,
    id: String,
    message: u64,
    index: usize,
}

fn allowed(name: &str) -> bool {
    !name.starts_with('.') && name.len() <= 180
        && !name.contains(['/', '\\', ':']) && !name.contains(char::is_control)
        && matches!(name.rsplit_once('.').map(|(_, x)| x.to_ascii_lowercase()).as_deref(),
            Some("png"|"jpg"|"jpeg"|"gif"|"webp"|"pdf"|"csv"|"tsv"|"txt"|"md"|"json"|"zip"|
                "doc"|"docx"|"xlsx"|"xls"|"pptx"|"mp3"|"mp4"|"wav"|"mov"|"html"|"svg"))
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

fn read_chunk(root: &Path, url: &str, offset: usize) -> Option<Value> {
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
    let mut f = std::fs::File::open(&checked).ok()?;
    let size = usize::try_from(f.metadata().ok()?.len()).ok()?;
    if size > MAX || offset > size { return None; }
    f.seek(SeekFrom::Start(offset as u64)).ok()?;
    let mut bytes = vec![0; (size-offset).min(192*1024)];
    f.read_exact(&mut bytes).ok()?;
    Some(json!({"size":size,"name":name,"data":STANDARD.encode(bytes)}))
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
    if req.files.len() > 8 || req.operation != "send" { return None; }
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
    if path == "/api/download" {
        let root = state.history.read().roots.get(&req.pane)?.clone();
        let snap: Value = serde_json::from_str(&state.snapshot.read()).ok()?;
        let pane = snap["panes"].as_array()?.iter().find(|p| p["id"] == req.pane)?;
        let msg = pane["chat"]["items"].as_array()?.iter().find(|m| m["id"] == req.message)?;
        let url = msg["outputs"][req.index]["url"].as_str()?.to_owned();
        return tokio::task::spawn_blocking(move || read_chunk(&root, &url, req.offset)).await.ok()?;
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
    state.tx.send(AppMsg::Companion(CompanionCmd::EditDraft {
        pane:req.pane, version:req.version, text:req.text, operation:req.operation, files:staged.0.clone(), reply
    })).ok()?;
    staged.0.clear();
    state.ctx.request_repaint();
    tokio::time::timeout(Duration::from_secs(8), rx.changed()).await.ok()?.ok()?;
    let result = rx.borrow().clone();
    if result.get("draft").is_some() {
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
    fn outputs_only_include_local_document_links_and_stay_in_project() {
        let links = links("[file](result.pdf) [site](https://example.org/doc.pdf) [key](.env) `[x](x.txt)`");
        assert_eq!(links.len(), 1);
        let root = std::env::temp_dir().join(random_token(20));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("result.pdf"), b"document").unwrap();
        assert_eq!(read_chunk(&root, "result.pdf", 3).unwrap()["data"], STANDARD.encode(b"ument"));
        assert!(read_chunk(&root, "../result.pdf", 0).is_none());
        assert!(read_chunk(&root, "result.pdf", 50).is_none());
        #[cfg(unix)] {
            std::os::unix::fs::symlink(root.join("result.pdf"), root.join("link.pdf")).unwrap();
            assert!(read_chunk(&root, "link.pdf", 0).is_none());
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
