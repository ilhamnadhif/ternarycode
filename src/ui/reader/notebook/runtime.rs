//! A local Python interpreter per tab. No notebook metadata is ever interpreted
//! as an executable, an argument, an environment variable or a kernel command.
use super::{Kind, Notebook, document::Document, t};
use eframe::egui;
use serde_json::Value;
use std::{io::{BufRead, BufReader, Read, Write}, path::Path, process::{Child, Stdio}, sync::mpsc};

pub(super) type Results = Vec<(usize, Value)>;
type Batch = Vec<(usize, String)>;
type Reply = Result<Results, &'static str>;

pub(super) struct Python {
    child: Child,
    send: mpsc::Sender<Batch>,
    receive: mpsc::Receiver<Reply>,
    pub running: bool,
}

impl Drop for Python {
    fn drop(&mut self) {
        crate::automations::kill_pid(self.child.id(), true);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Python {
    pub fn start(file: &Path, ctx: egui::Context) -> Result<Self, &'static str> {
        let path = tc_chat::merge_user_path(std::env::var("PATH").ok().as_deref());
        let exe = tc_chat::transport::resolve_executable(if cfg!(windows) { "python" } else { "python3" }, Some(&path));
        let missing = t("Python 3 was not found. Install Python 3 and reopen TernaryCode.");
        if !exe.is_absolute() { return Err(missing); }
        let mut cmd = crate::platform::command(exe);
        cmd.current_dir(file.parent().ok_or(missing)?)
            .args(["-I", "-u", "-c", include_str!("python.py")])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .env_clear().env("PATH", path).env("MPLBACKEND", "Agg");
        for key in ["HOME", "USER", "LANG", "TMPDIR", "TMP", "TEMP", "SystemRoot", "USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
            if let Some(value) = std::env::var_os(key) { cmd.env(key, value); }
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = cmd.spawn().map_err(|_| missing)?;
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (send, requests) = mpsc::channel::<Batch>();
        let (replies, receive) = mpsc::channel();
        let shell = Self { child, send, receive, running: false };
        // Pipe I/O, including a blocked or non-terminating cell, never runs on the UI thread.
        std::thread::Builder::new().name("notebook-python".into()).spawn(move || {
            for batch in requests {
                let result = execute(batch, &mut input, &mut output);
                let failed = result.is_err();
                if replies.send(result).is_err() { break; }
                ctx.request_repaint();
                if failed { break; }
            }
        }).map_err(|_| t("Could not start the notebook runtime."))?;
        Ok(shell)
    }

    pub fn run(&mut self, batch: Batch) -> Result<(), &'static str> {
        self.send.send(batch).map_err(|_| t("Python stopped. Start it again to run cells."))?;
        self.running = true;
        Ok(())
    }

    pub fn poll(&mut self) -> Option<Reply> {
        if !self.running { return None; }
        let result = match self.receive.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err(t("Python stopped unexpectedly.")),
        };
        self.running = false;
        Some(result)
    }
}

fn execute(batch: Batch, input: &mut impl Write, output: &mut impl BufRead) -> Reply {
    let mut results = Vec::new();
    let mut remaining = 4 << 20;
    let stopped = t("Python stopped unexpectedly. Check your Python 3 installation.");
    for (i, source) in batch {
        writeln!(input, "{}", Value::String(source)).and_then(|_| input.flush()).map_err(|_| stopped)?;
        let mut response = String::new();
        let n = output.take(remaining).read_line(&mut response).map_err(|_| stopped)?;
        if n == 0 { return Err(stopped); }
        if !response.ends_with('\n') { return Err(t("Cell output is too large. Previous outputs were kept.")); }
        remaining -= n as u64;
        let reply: Value = serde_json::from_str(&response).map_err(|_| stopped)?;
        let outputs = reply["outputs"].as_array().ok_or(stopped)?;
        let error = outputs.iter().any(|o| o["output_type"] == "error");
        results.push((i, reply));
        if error { break; }
    }
    Ok(results)
}

impl Notebook {
    pub fn batch(&self, index: Option<usize>) -> Result<Batch, &'static str> {
        let mut batch = Vec::new();
        let invalid = t("Only editable Python cells can run locally.");
        if !matches!(self.syntax.as_str(), "" | "py") { return Err(invalid); }
        for (i, cell) in self.document.as_ref().ok_or(invalid)?.cells.iter().enumerate() {
            if index.is_some_and(|n| i != n) || !matches!(self.blocks[cell.block].kind, Kind::Input(_))
                || cell.text.trim().is_empty() { continue; }
            if !cell.editable || !matches!(self.blocks[cell.block].content, super::Content::Code(_)) {
                return Err(t("Run only fully visible, editable code cells."));
            }
            batch.push((i, cell.text.clone()));
        }
        if batch.is_empty() { return Err(t("There is no code to run.")); }
        Ok(batch)
    }
}

pub(super) fn apply(doc: &Document, text: &str, results: Results) -> Result<(String, usize), &'static str> {
    let last = results.last().ok_or(t("Python returned no results."))?.0;
    let mut updated = super::document::body(text).to_owned();
    for (index, result) in results.into_iter().rev() {
        let range = doc.cells[index].range.clone();
        let mut cell: Value = serde_json::from_str(&updated[range.clone()]).map_err(|_| t("Could not read cell."))?;
        cell["outputs"] = result["outputs"].clone();
        cell["execution_count"] = result["execution_count"].clone();
        updated.replace_range(range, &cell.to_string());
    }
    if !super::document::valid_size(&updated) { return Err(t("Output exceeds the notebook size limit.")); }
    Ok((super::document::with_bom(text, updated), last))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::reader::notebook::parse;
    use serde_json::json;

    #[test]
    fn stop_batch_at_first_error_and_retain_unexecuted_outputs() {
        let text = json!({"cells":[
            {"cell_type":"code","source":"a=3","metadata":{"tag":"x"}},
            {"cell_type":"markdown","source":"# Results"},
            {"cell_type":"code","source":"1/0"},
            {"cell_type":"code","source":"a","outputs":[{"text":"cached"}]}]}).to_string();
        let book = parse(text.as_bytes());
        let mut input = Vec::new();
        let mut output = &br#"{"execution_count":1,"outputs":[]}
{"execution_count":2,"outputs":[{"output_type":"error","ename":"ZeroDivisionError"}]}
"#[..];
        let results = execute(book.batch(None).unwrap(), &mut input, &mut output).unwrap();
        assert_eq!(input, b"\"a=3\"\n\"1/0\"\n");
        let (next, i) = apply(book.document.as_ref().unwrap(), &text, results).unwrap();
        assert_eq!(i, 2);
        let v: Value = serde_json::from_str(&next).unwrap();
        assert_eq!(v["cells"][0]["execution_count"], 1);
        assert_eq!(v["cells"][0]["metadata"]["tag"], "x");
        assert_eq!(v["cells"][2]["outputs"][0]["ename"], "ZeroDivisionError");
        assert_eq!(v["cells"][3]["outputs"][0]["text"], "cached");
    }
}
