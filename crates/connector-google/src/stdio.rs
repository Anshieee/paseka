//! The C11 stdio side of a run (ADR-0056): one `Request` line on stdin, then one `Line` per line
//! on stdout, each item followed by its checkpoint, and `done` or `error` last.

use std::io::{self, BufRead, Write};
use std::process::ExitCode;

use paseka_contracts::generated::c11::{Error, ErrorCode, Item, Line, LineType, Request};

/// C11 `x-stdio.max_line_bytes`: the most bytes of a line, its newline aside, the runner keeps.
const MAX_LINE: usize = 1_052_672;

/// One run of `program` with `args`, the arguments after the program, on `input` and `output`:
/// `run` puts the lines of the request and gives the cursor `done` carries. The run's last line
/// is `done`, exit 0, or `error`, exit 1, which stderr repeats.
pub fn main<W: Write>(
    program: &str,
    args: &[String],
    input: &mut impl BufRead,
    output: W,
    run: impl FnOnce(&Request, &mut Out<W>) -> Result<Option<String>, Error>,
) -> ExitCode {
    let mut out = Out::new(output);
    let outcome = request(input).and_then(|request| {
        if args.is_empty() {
            run(&request, &mut out)
        } else {
            Err(fail(
                ErrorCode::BadRequest,
                format!("unknown arguments {args:?}"),
            ))
        }
    });
    let written = match outcome {
        Ok(cursor) => out.done(cursor).map(|()| ExitCode::SUCCESS),
        Err(error) => {
            eprintln!("{program}: {}: {}", error.code.as_str(), error.message);
            out.error(error).map(|()| ExitCode::FAILURE)
        }
    };
    written.unwrap_or_else(|e| {
        eprintln!("{program}: stdout: {e}");
        ExitCode::FAILURE
    })
}

/// The C11 `Error` of `code` with `message`.
pub fn fail(code: ErrorCode, message: impl Into<String>) -> Error {
    Error {
        code,
        message: message.into(),
        retry_after: None,
    }
}

/// The run's `Request`, the first line of `input`.
///
/// # Errors
/// `internal` when `input` cannot be read; `bad_request` when the line is not a C11 `Request`
/// with every field and a `limit` above 0.
fn request(input: &mut impl BufRead) -> Result<Request, Error> {
    let mut text = String::new();
    input
        .read_line(&mut text)
        .map_err(|e| fail(ErrorCode::Internal, format!("stdin: {e}")))?;
    let bad = |e: serde_json::Error| fail(ErrorCode::BadRequest, format!("request: {e}"));
    let value: serde_json::Value = serde_json::from_str(text.trim_end()).map_err(bad)?;
    let fields = ["contract", "cursor", "limit", "key_file", "data_dir"];
    if let Some(missing) = fields.iter().find(|field| value.get(field).is_none()) {
        return Err(fail(
            ErrorCode::BadRequest,
            format!("request: lacks {missing}"),
        ));
    }
    let request: Request = serde_json::from_value(value).map_err(bad)?;
    if request.limit == 0 {
        return Err(fail(ErrorCode::BadRequest, "request: limit is 0"));
    }
    Ok(request)
}

/// The run's stdout: one JSON `Line` per line, flushed after each checkpoint.
pub struct Out<W: Write> {
    writer: W,
}

impl<W: Write> Out<W> {
    /// The lines of a run written to `writer`.
    pub fn new(writer: W) -> Self {
        Self { writer }
    }

    /// Writes `item`, or its `too_large` line when the item's line is over C11's
    /// `max_line_bytes`, then its checkpoint at `cursor`, and flushes both.
    ///
    /// # Errors
    /// `internal` when the item does not serialize or stdout fails.
    pub fn item(&mut self, item: Item, cursor: String) -> Result<(), Error> {
        let mut put = line(LineType::Item);
        put.external_id = Some(item.external_id.clone());
        put.who = item.who;
        put.at = item.at;
        put.kind = Some(item.kind);
        put.text = Some(item.text);
        put.bytes_b64 = Some(item.bytes_b64);
        let bytes = serde_json::to_vec(&put)
            .map_err(|e| fail(ErrorCode::Internal, format!("an item: {e}")))?;
        if bytes.len() > MAX_LINE {
            return self.too_large(item.external_id, cursor);
        }
        let mut checkpoint = line(LineType::Checkpoint);
        checkpoint.cursor = Some(cursor);
        (self.writer.write_all(&bytes))
            .and_then(|()| self.writer.write_all(b"\n"))
            .and_then(|()| self.write(&checkpoint))
            .and_then(|()| self.writer.flush())
            .map_err(|e| fail(ErrorCode::Internal, format!("stdout: {e}")))
    }

    /// Writes a `too_large` line for `external_id`, an item the run cannot deliver whole, then
    /// its checkpoint at `cursor`, and flushes both.
    ///
    /// # Errors
    /// `internal` when stdout fails.
    pub fn too_large(&mut self, external_id: String, cursor: String) -> Result<(), Error> {
        let mut skipped = line(LineType::TooLarge);
        skipped.external_id = Some(external_id);
        let mut checkpoint = line(LineType::Checkpoint);
        checkpoint.cursor = Some(cursor);
        self.write(&skipped)
            .and_then(|()| self.write(&checkpoint))
            .and_then(|()| self.writer.flush())
            .map_err(|e| fail(ErrorCode::Internal, format!("stdout: {e}")))
    }

    /// Writes the run's last line, `done` with `cursor` when it moved.
    ///
    /// # Errors
    /// Stdout fails.
    pub fn done(&mut self, cursor: Option<String>) -> io::Result<()> {
        let mut done = line(LineType::Done);
        done.cursor = cursor;
        self.write(&done).and_then(|()| self.writer.flush())
    }

    /// Writes the run's last line, `error` with the code and message of `error`.
    ///
    /// # Errors
    /// Stdout fails.
    pub fn error(&mut self, error: Error) -> io::Result<()> {
        let mut line = line(LineType::Error);
        line.code = Some(error.code);
        line.message = Some(error.message);
        line.retry_after = error.retry_after;
        self.write(&line).and_then(|()| self.writer.flush())
    }

    fn write(&mut self, line: &Line) -> io::Result<()> {
        serde_json::to_writer(&mut self.writer, line)?;
        self.writer.write_all(b"\n")
    }
}

/// An empty line of `type`.
fn line(r#type: LineType) -> Line {
    Line {
        r#type,
        external_id: None,
        who: None,
        at: None,
        kind: None,
        text: None,
        bytes_b64: None,
        cursor: None,
        code: None,
        message: None,
        retry_after: None,
    }
}
